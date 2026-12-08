//! Targeted stack spilling on already optimized Wasm. The only extra data
//! is a compact index into the emitted body (never a duplicate of its code).
use crate::{
    analysis::{Analysis, Func, Op, RegionKind},
    capture_index::CaptureRecord,
    instrument::Encoder,
    scan::{ety, ty},
};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;
use wasm_encoder::{self as e, BlockType as B, Instruction as I, reencode::Reencode};
use wasmparser::{self as p, Operator as O};
#[derive(Default)]
pub(super) struct SpillPlan {
    // A spill preserves the accessible segment of the original operand stack.
    spills: BTreeMap<usize, Vec<u32>>,
    slots: BTreeMap<(usize, u8), u32>,
    slot_types: Vec<u8>,
    captured: BTreeMap<(usize, u8), u32>,
    site_carries: BTreeMap<usize, Vec<u8>>,
    region_carries: BTreeMap<usize, Vec<u8>>,
}
impl SpillPlan {
    fn slot(&mut self, stack: usize, t: u8, base: u32) -> u32 {
        *self.slots.entry((stack, t)).or_insert_with(|| {
            let i = base + self.slot_types.len() as u32;
            self.slot_types.push(t);
            i
        })
    }
}
pub(super) fn plan_spills(data: &[u8], meta: &Analysis) -> Result<BTreeMap<u32, SpillPlan>> {
    let mut plans = BTreeMap::new();
    let mut validator = p::Validator::new_with_features(p::WasmFeatures::all());
    let mut alloc = p::FuncValidatorAllocations::default();
    let mut counts = [0usize; 3];
    for payload in p::Parser::new(0).parse_all(data) {
        if let p::ValidPayload::Func(fun, body) = validator.payload(&payload?)? {
            let idx = fun.index;
            let Some(f) = meta.get(&idx).filter(|f| !f.sites.is_empty()) else {
                continue;
            };
            let mut v = fun.into_validator(alloc);
            v.read_locals(&mut body.get_binary_reader())?;
            let mut r = body.get_operators_reader()?;
            let mut plan = SpillPlan::default();
            let base = f.locals.len() as u32 + 1;
            let mut pc = 0;
            while !r.eof() {
                let offset = r.original_position();
                let op = r.read()?;
                let height = v.operand_stack_height() as usize;
                let parent = v.get_control_frame(0).context("no control frame")?;
                let floor = parent.height;
                let mut need = false;
                if !parent.unreachable {
                    if let Some(&argc) = f.sites.get(&pc) {
                        let count = height.checked_sub(argc).context("bad call stack")?;
                        ensure!(count >= floor, "call consumes operands below control base");
                        if count > 0 {
                            plan.site_carries.insert(
                                pc,
                                (0..count)
                                    .map(|i| {
                                        ty(v.get_operand_type(height - 1 - i)
                                            .flatten()
                                            .context("unknown carry shape")?)
                                    })
                                    .collect::<Result<Vec<_>>>()?,
                            );
                        }
                        for i in 0..count {
                            let t = ty(v
                                .get_operand_type(height - 1 - i)
                                .flatten()
                                .context("unknown carryover")?)?;
                            let slot = plan.slot(i, t, base);
                            plan.captured.insert((i, t), slot);
                        }
                        if count > floor {
                            need = true;
                            counts[0] += 1;
                        }
                    } else if let Op::Block {
                        params, end, kind, ..
                    } = f.ops[pc]
                    {
                        // Before a fork-bearing child region, preserve values
                        // that become inaccessible below its control base.
                        if f.sites.range(pc + 1..end).next().is_some() {
                            let new_floor = height
                                .checked_sub(params + usize::from(kind == RegionKind::If))
                                .context("bad block stack")?;
                            ensure!(
                                new_floor >= floor,
                                "block consumes operands below control base"
                            );
                            if new_floor > 0 {
                                plan.region_carries.insert(
                                    pc,
                                    (0..new_floor)
                                        .map(|i| {
                                            ty(v.get_operand_type(height - 1 - i)
                                                .flatten()
                                                .context("unknown region shape")?)
                                        })
                                        .collect::<Result<Vec<_>>>()?,
                                );
                            }
                            if new_floor > floor {
                                need = true;
                                counts[1] += 1;
                            }
                        }
                    }
                }
                if need {
                    let slots = (floor..height)
                        .map(|i| {
                            let t = ty(v
                                .get_operand_type(height - 1 - i)
                                .flatten()
                                .context("unknown spill")?)?;
                            Ok(plan.slot(i, t, base))
                        })
                        .collect::<Result<Vec<_>>>()?;
                    counts[2] += slots.len();
                    plan.spills.insert(pc, slots);
                }
                v.op(offset, &op)?;
                pc += 1;
            }
            ensure!(pc == f.ops.len(), "body analysis mismatch");
            alloc = v.into_allocations();
            plans.insert(idx, plan);
        }
    }
    eprintln!(
        "direct spill sites: {} calls, {} control openers, {} spilled values",
        counts[0], counts[1], counts[2]
    );
    Ok(plans)
}
pub(super) fn instrument_function(
    enc: &mut Encoder<'_>,
    function_id: u32,
    function: &Func,
    body: p::FunctionBody<'_>,
    plan: SpillPlan,
) -> Result<(e::Function, CaptureRecord)> {
    let mut locals = vec![];
    for l in body.get_locals_reader()? {
        let (n, t) = l?;
        locals.push((n, enc.val_type(t).map_err(|e| anyhow::anyhow!("{e:?}"))?));
    }
    let selector = function.locals.len() as u32;
    locals.push((1, e::ValType::I32));
    for &t in &plan.slot_types {
        locals.push((1, ety(t)));
    }
    let mut output = e::Function::new(locals);
    let ret = enc.bt(&[], &enc.s.fsig(function_id).results);
    output.instruction(&I::Block(ret));
    output.instruction(&I::Block(B::Empty));
    output.instruction(&I::TryTable(
        ret,
        std::borrow::Cow::Owned(vec![e::Catch::One { tag: 0, label: 0 }]),
    ));
    let mut types = function.locals.clone();
    types.push(0x7f);
    types.extend(&plan.slot_types);
    let mut capture = function.union.clone();
    capture.extend(plan.captured.values().copied());
    capture.sort_unstable();
    capture.dedup();
    let mut offsets = vec![];
    let mut site_carries = vec![];
    let mut region_carries = vec![];
    let mut r = body.get_operators_reader()?;
    let mut pc = 0;
    let mut depth = 0u32;
    while !r.eof() {
        let op = r.read()?;
        if matches!(op, O::End) && depth == 0 {
            output.instruction(&I::Br(2));
            output.instruction(&I::End);
            output.instruction(&I::Unreachable);
            output.instruction(&I::End);
            enc.save(
                &mut output,
                function_id,
                if function.sites.len() == 1 {
                    Some(0)
                } else {
                    None
                },
                selector,
                &types,
                &capture,
            );
            output.instruction(&I::Throw(0));
            output.instruction(&I::End);
            output.instruction(&I::End);
            break;
        }
        if let Some(slots) = plan.spills.get(&pc) {
            for &i in slots.iter().skip(1).rev() {
                output.instruction(&I::LocalSet(i));
            }
            if let Some(&i) = slots.first() {
                output.instruction(&I::LocalTee(i));
            }
            for &i in slots.iter().skip(1) {
                output.instruction(&I::LocalGet(i));
            }
        }
        if let Some(shape) = plan.region_carries.get(&pc) {
            region_carries.push((output.byte_len(), shape.clone()));
        }
        if function.sites.contains_key(&pc) {
            if let Some(shape) = plan.site_carries.get(&pc) {
                site_carries.push((offsets.len(), shape.clone()));
            }
            if function.sites.len() > 1 {
                output.instruction(&I::I32Const(offsets.len() as i32));
                output.instruction(&I::LocalSet(selector));
            }
            output.instruction(
                &enc.instruction(op.clone())
                    .map_err(|e| anyhow::anyhow!("{e:?}"))?,
            );
            offsets.push(output.byte_len());
        } else {
            let shift = |d: u32| if d == depth { d + 2 } else { d };
            match &op {
                O::Br { relative_depth } => {
                    output.instruction(&I::Br(shift(*relative_depth)));
                }
                O::BrIf { relative_depth } => {
                    output.instruction(&I::BrIf(shift(*relative_depth)));
                }
                O::BrTable { targets } => {
                    let ts = targets
                        .targets()
                        .map(|d| d.map(shift))
                        .collect::<std::result::Result<Vec<_>, _>>()?;
                    output.instruction(&I::BrTable(
                        std::borrow::Cow::Owned(ts),
                        shift(targets.default()),
                    ));
                }
                _ => {
                    output.instruction(
                        &enc.instruction(op.clone())
                            .map_err(|e| anyhow::anyhow!("{e:?}"))?,
                    );
                }
            }
        }
        match op {
            O::Block { .. } | O::Loop { .. } | O::If { .. } => depth += 1,
            O::End if depth > 0 => depth -= 1,
            _ => {}
        }
        pc += 1;
    }
    ensure!(offsets.len() == function.sites.len(), "lost capture sites");
    let slots = plan
        .captured
        .iter()
        .map(|(&(i, t), &l)| (i, t, l))
        .collect();
    Ok((
        output,
        CaptureRecord {
            function_id,
            captured_locals: capture,
            spill_slots: slots,
            resume_offsets: offsets,
            site_carries,
            region_carries,
        },
    ))
}
