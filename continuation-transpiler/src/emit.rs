//! Emit a structured native continuation for one captured call site.
use anyhow::{Context, Result, bail, ensure};
use std::borrow::Cow;
use wasm_encoder::reencode::{Reencode, RoundtripReencoder};
use wasm_encoder::{self as enc, Instruction as I};
use wasmparser::{self as parser, Operator};

use crate::function::{Function, RegionKind, ResumeSite};
use crate::index::CaptureRecord;
use crate::types::{F32, F64, I32, I64, ModuleTypes, capture_type, encode_type};

pub(crate) struct Continuation {
    pub(crate) type_id: u32,
    pub(crate) name: String,
    pub(crate) body: enc::Function,
}

struct Emitter<'a, 'wasm> {
    types: &'a mut ModuleTypes,
    function: &'a Function<'wasm>,
    record: &'a CaptureRecord,
    site: &'a ResumeSite,
    body: enc::Function,
    local_shift: u32,
    // Original region IDs for labels in the generated function. None means
    // a synthetic label introduced to resume a partial loop iteration.
    labels: Vec<Option<usize>>,
}

impl Emitter<'_, '_> {
    fn emit(&mut self, instruction: I) {
        self.body.instruction(&instruction);
    }

    fn branch_depth(&self, original_depth: u32) -> Result<u32> {
        let mut original = 0;
        for (depth, label) in self.labels.iter().rev().enumerate() {
            if label.is_some() {
                if original == original_depth {
                    return Ok(depth as u32);
                }
                original += 1;
            }
        }
        bail!("invalid original branch depth {original_depth}")
    }

    fn copy(&mut self, start: usize, end: usize) -> Result<()> {
        for pc in start..end {
            self.copy_operator(pc)?;
        }
        Ok(())
    }

    // Original functions, tables and globals still have the same indices in
    // the combined module. Only local indices and branch depths need editing.
    fn copy_operator(&mut self, pc: usize) -> Result<()> {
        let span = &self.function.ops[pc];
        match &span.op {
            Operator::LocalGet { local_index } => {
                self.emit(I::LocalGet(self.local_shift + local_index))
            }
            Operator::LocalSet { local_index } => {
                self.emit(I::LocalSet(self.local_shift + local_index))
            }
            Operator::LocalTee { local_index } => {
                self.emit(I::LocalTee(self.local_shift + local_index))
            }
            Operator::Br { relative_depth } => {
                self.emit(I::Br(self.branch_depth(*relative_depth)?))
            }
            Operator::BrIf { relative_depth } => {
                self.emit(I::BrIf(self.branch_depth(*relative_depth)?))
            }
            Operator::BrTable { targets } => {
                let depths = targets
                    .targets()
                    .map(|depth| self.branch_depth(depth?))
                    .collect::<Result<Vec<_>>>()?;
                self.emit(I::BrTable(
                    Cow::Owned(depths),
                    self.branch_depth(targets.default())?,
                ));
            }
            Operator::TryTable { try_table } => {
                let mut catches = Vec::new();
                for catch in &try_table.catches {
                    catches.push(match *catch {
                        parser::Catch::One { tag, label } => enc::Catch::One {
                            tag,
                            label: self.branch_depth(label)?,
                        },
                        parser::Catch::OneRef { tag, label } => enc::Catch::OneRef {
                            tag,
                            label: self.branch_depth(label)?,
                        },
                        parser::Catch::All { label } => enc::Catch::All {
                            label: self.branch_depth(label)?,
                        },
                        parser::Catch::AllRef { label } => enc::Catch::AllRef {
                            label: self.branch_depth(label)?,
                        },
                    });
                }
                let block = RoundtripReencoder.block_type(try_table.ty)?;
                self.emit(I::TryTable(block, Cow::Owned(catches)));
            }
            // The prototype does not reconstruct dropped passive segments.
            Operator::MemoryInit { .. }
            | Operator::DataDrop { .. }
            | Operator::TableInit { .. }
            | Operator::ElemDrop { .. } => bail!("segment operation not supported in continuation"),
            _ => {
                self.body
                    .raw(self.function.bytes[span.start..span.end].iter().copied());
            }
        }

        if let Some(region) = span.region {
            self.labels.push(Some(region));
        } else if matches!(span.op, Operator::End) {
            ensure!(
                self.labels.pop().flatten().is_some(),
                "unbalanced copied region"
            );
        }
        Ok(())
    }

    fn zero(&mut self, ty: u8) -> Result<()> {
        self.emit(match ty {
            I32 => I::I32Const(0),
            I64 => I::I64Const(0),
            F32 => I::F32Const(0.0f32.into()),
            F64 => I::F64Const(0.0f64.into()),
            _ => bail!("unsupported zero type"),
        });
        Ok(())
    }

    fn restore_operand(&mut self, position: usize, ty: u8) -> Result<()> {
        let local = *self
            .record
            .spill_slots
            .get(&(position, ty))
            .with_context(|| format!("missing captured operand {position} of type {ty:#x}"))?;
        self.emit(I::LocalGet(self.local_shift + local));
        Ok(())
    }

    // Restore only the stack portion visible inside the current structured
    // region. A selected if-arm gets a constant condition; dummy parameters
    // are replaced by the saved operands at the next active boundary.
    fn restore_stack(&mut self, base: usize, params: usize, child: Option<usize>) -> Result<()> {
        for _ in 0..params {
            self.emit(I::Drop);
        }

        if let Some(id) = child {
            let region = &self.function.regions[id];
            for position in base..region.entry_stack.len() {
                let ty = region.entry_stack[position];
                if position < region.base {
                    self.restore_operand(position, ty)?;
                } else if region.kind == RegionKind::If && position + 1 == region.entry_stack.len()
                {
                    let in_else = region.otherwise.is_some_and(|p| self.site.pc > p);
                    self.emit(I::I32Const(if in_else { 0 } else { 1 }));
                } else {
                    self.zero(ty)?;
                }
            }
        } else {
            let carry_count = self.site.stack.len() - self.site.results.len();
            for position in base..self.site.stack.len() {
                if position < carry_count {
                    self.restore_operand(position, self.site.stack[position])?;
                } else {
                    // The completed callee's result is a continuation argument.
                    self.emit(I::LocalGet((position - carry_count) as u32));
                }
            }
        }
        Ok(())
    }

    // A fork inside a loop resumes the partial first iteration, then enters
    // the untouched original loop on a backedge. No recurring resume checks.
    fn emit_partial_loop(&mut self, level: usize) -> Result<()> {
        let id = self.site.path[level];
        let region = &self.function.regions[id];
        let Operator::Loop { blockty } = self.function.ops[region.open].op else {
            bail!("expected active loop");
        };
        let (params, results) = self.types.block_signature(blockty)?;
        let exit = self.types.block_type(&params, &results);
        let again = self.types.block_type(&params, &params);

        self.emit(I::Block(exit));
        self.labels.push(None);
        self.emit(I::Block(again));
        self.labels.push(Some(id));
        self.emit_active_region(level)?;
        self.emit(I::Br(1)); // first iteration fell through with loop results
        self.emit(I::End);
        ensure!(
            self.labels.pop() == Some(Some(id)),
            "bad partial iteration label"
        );

        // A branch to the old loop label reaches this complete original loop.
        self.copy(region.open, region.end + 1)?;
        self.emit(I::End);
        ensure!(self.labels.pop() == Some(None), "bad loop exit label");
        Ok(())
    }

    // Skip the prefix of each active region; recurse into the child region
    // containing the fork and copy the ordinary suffix after that child.
    fn emit_active_region(&mut self, level: usize) -> Result<()> {
        let id = self.site.path[level];
        let region = &self.function.regions[id];
        let in_else =
            region.kind == RegionKind::If && region.otherwise.is_some_and(|p| self.site.pc > p);
        let start = if id == 0 {
            0
        } else if in_else {
            region.otherwise.unwrap() + 1
        } else {
            region.open + 1
        };
        let end = if region.kind == RegionKind::If && !in_else {
            region.otherwise.unwrap_or(region.end)
        } else {
            region.end
        };

        let child = self.site.path.get(level + 1).copied();
        let next = child
            .map(|id| self.function.regions[id].open)
            .unwrap_or(self.site.pc);
        ensure!(start <= next && next <= end, "site outside active arm");
        self.restore_stack(region.base, region.params.len(), child)?;

        let Some(id) = child else {
            return self.copy(next, end);
        };
        let inner = &self.function.regions[id];
        if inner.kind == RegionKind::Loop {
            self.emit_partial_loop(level + 1)?;
        } else {
            self.copy_operator(inner.open)?;
            if inner.kind == RegionKind::If && inner.otherwise.is_some_and(|p| self.site.pc > p) {
                // Preserve the other arm for Wasm's structured typing; the
                // restored condition selects the captured else-arm.
                self.copy(inner.open + 1, inner.otherwise.unwrap() + 1)?;
                self.emit_active_region(level + 1)?;
            } else {
                self.emit_active_region(level + 1)?;
                if let Some(otherwise) = inner.otherwise {
                    self.copy(otherwise, inner.end)?;
                }
            }
            self.copy_operator(inner.end)?;
        }
        self.copy(inner.end + 1, end)
    }
}

pub(crate) fn emit_continuation(
    types: &mut ModuleTypes,
    function: &Function<'_>,
    record: &CaptureRecord,
    function_id: u32,
    site_id: u32,
) -> Result<Continuation> {
    let site = function
        .sites
        .get(&site_id)
        .context("missing resume site")?;

    // Parameters: returned values, followed by the captured local bit patterns.
    let mut params = site.results.clone();
    for &local in &record.captured_locals {
        params.push(capture_type(function.locals[local as usize]));
    }
    let type_id = types.type_id(&params, &function.results);
    let local_shift = params.len() as u32;
    let mut body =
        enc::Function::new_with_locals_types(function.locals.iter().copied().map(encode_type));

    for (i, &local) in record.captured_locals.iter().enumerate() {
        body.instruction(&I::LocalGet(site.results.len() as u32 + i as u32));
        match function.locals[local as usize] {
            F32 => {
                body.instruction(&I::F32ReinterpretI32);
            }
            F64 => {
                body.instruction(&I::F64ReinterpretI64);
            }
            _ => {}
        }
        body.instruction(&I::LocalSet(local_shift + local));
    }

    let mut emitter = Emitter {
        types,
        function,
        record,
        site,
        body,
        local_shift,
        labels: vec![Some(0)],
    };
    emitter.emit_active_region(0)?;
    ensure!(emitter.labels == [Some(0)], "unbalanced generated function");
    emitter.emit(I::End);

    Ok(Continuation {
        type_id,
        name: format!("r{function_id}_{site_id}"),
        body: emitter.body,
    })
}
