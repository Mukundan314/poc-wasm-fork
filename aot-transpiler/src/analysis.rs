//! Control flow and backward local liveness. No interpreter IR is retained.
use crate::scan::{Scan, ty};
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeMap;
use wasmparser::{self as p, Operator as O};

// The spill planner only needs control boundaries and the call argument count.
// Liveness additionally needs local use/def and branch targets.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RegionKind {
    Block,
    Loop,
    If,
}

pub(crate) enum Op {
    Block {
        kind: RegionKind,
        params: usize,
        end: usize,
        otherwise: Option<usize>,
    },
    Else,
    End,
    Br {
        depth: u32,
    },
    BrIf {
        depth: u32,
    },
    BrTable {
        targets: Vec<u32>,
        default: u32,
    },
    Stop,
    Get {
        index: u32,
    },
    Set {
        index: u32,
    },
    Other,
}

pub(crate) struct Func {
    pub(crate) locals: Vec<u8>,
    pub(crate) ops: Vec<Op>,
    pub(crate) sites: BTreeMap<usize, usize>, // operator index -> argument count
    pub(crate) union: Vec<u32>,               // union of live locals after fork sites
}

pub(crate) type Analysis = BTreeMap<u32, Func>;

fn successors(ops: &[Op]) -> Result<Vec<Vec<usize>>> {
    let n = ops.len();
    let mut out = vec![vec![]; n];
    let mut nesting: Vec<usize> = vec![];
    let target = |stack: &[usize], depth: u32| -> Result<usize> {
        let d = depth as usize;
        if d == stack.len() {
            return Ok(n);
        }
        ensure!(d < stack.len(), "branch depth");
        let begin = stack[stack.len() - 1 - d];
        if let Op::Block { kind, end, .. } = ops[begin] {
            Ok(if kind == RegionKind::Loop {
                begin + 1
            } else {
                end + 1
            })
        } else {
            bail!("bad control")
        }
    };
    for (pc, op) in ops.iter().enumerate() {
        let mut next = vec![];
        match op {
            Op::Block {
                kind,
                end,
                otherwise,
                ..
            } => {
                nesting.push(pc);
                next.push(pc + 1);
                if *kind == RegionKind::If {
                    next.push(otherwise.map_or(*end, |e| e + 1));
                }
            }
            Op::Else => {
                let begin = *nesting.last().context("else")?;
                if let Op::Block { end, .. } = ops[begin] {
                    next.push(end + 1)
                } else {
                    bail!("else control")
                }
            }
            Op::End => {
                if nesting.pop().is_some() {
                    next.push(pc + 1)
                }
            }
            Op::Br { depth } => next.push(target(&nesting, *depth)?),
            Op::BrIf { depth } => {
                next.push(pc + 1);
                next.push(target(&nesting, *depth)?);
            }
            Op::BrTable { targets, default } => {
                for &d in targets.iter().chain(std::iter::once(default)) {
                    next.push(target(&nesting, d)?)
                }
            }
            Op::Stop => {}
            _ => next.push(pc + 1),
        }
        next.retain(|&v| v < n);
        next.sort_unstable();
        next.dedup();
        out[pc] = next;
    }
    Ok(out)
}
fn live_bits(ops: &[Op], locals: usize, succ: &[Vec<usize>]) -> Vec<u64> {
    let words = locals.div_ceil(64);
    if words == 0 {
        return vec![];
    }
    let mut bits = vec![0u64; ops.len() * words];
    let mut tmp = vec![0u64; words];
    loop {
        let mut changed = false;
        for i in (0..ops.len()).rev() {
            tmp.fill(0);
            for &j in &succ[i] {
                for w in 0..words {
                    tmp[w] |= bits[j * words + w]
                }
            }
            match ops[i] {
                Op::Set { index } => tmp[index as usize / 64] &= !(1u64 << (index % 64)),
                Op::Get { index } => tmp[index as usize / 64] |= 1u64 << (index % 64),
                _ => {}
            }
            let row = &mut bits[i * words..(i + 1) * words];
            if row != tmp {
                row.copy_from_slice(&tmp);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    bits
}
fn liveness(ops: &[Op], locals: usize, sites: &BTreeMap<usize, usize>) -> Result<Vec<u32>> {
    let succ = successors(ops)?;
    let words = locals.div_ceil(64);
    if words == 0 {
        return Ok(vec![]);
    }
    let bits = live_bits(ops, locals, &succ);
    let mut union = vec![0u64; words];
    for &pc in sites.keys() {
        for &j in &succ[pc] {
            for w in 0..words {
                union[w] |= bits[j * words + w]
            }
        }
    }
    Ok((0..locals)
        .filter(|&i| union[i / 64] & (1 << (i % 64)) != 0)
        .map(|i| i as u32)
        .collect())
}
pub(crate) fn analyze(data: &[u8], s: &Scan, reach: &[bool]) -> Result<Analysis> {
    let mut functions = BTreeMap::new();
    let mut validator = p::Validator::new_with_features(p::WasmFeatures::all());
    let mut alloc = p::FuncValidatorAllocations::default();
    for payload in p::Parser::new(0).parse_all(data) {
        if let p::ValidPayload::Func(fun, body) = validator.payload(&payload?)? {
            let idx = fun.index;
            if !reach[idx as usize] {
                continue;
            }
            let mut v = fun.into_validator(alloc);
            v.read_locals(&mut body.get_binary_reader())?;
            let locals = (0..v.len_locals())
                .map(|i| ty(v.get_local_type(i).unwrap()))
                .collect::<Result<Vec<_>>>()?;
            let mut ops = vec![];
            let mut nesting: Vec<usize> = vec![];
            let mut sites = BTreeMap::new();
            let mut r = body.get_operators_reader()?;
            while !r.eof() {
                let offset = r.original_position();
                let op = r.read()?;
                let pc = ops.len();
                if !v.get_control_frame(0).is_some_and(|f| f.unreachable) {
                    let argc = match &op {
                        O::Call { function_index } if reach[*function_index as usize] => {
                            Some(s.fsig(*function_index).params.len())
                        }
                        O::CallIndirect {
                            type_index,
                            table_index,
                        } if s.indirect(*type_index, *table_index, reach) => {
                            Some(s.sigs[*type_index as usize].params.len() + 1)
                        }
                        _ => None,
                    };
                    if let Some(argc) = argc {
                        sites.insert(pc, argc);
                    }
                }
                let item = match &op {
                    O::Block { blockty } | O::Loop { blockty } | O::If { blockty } => {
                        let kind = match op {
                            O::Loop { .. } => RegionKind::Loop,
                            O::If { .. } => RegionKind::If,
                            _ => RegionKind::Block,
                        };
                        nesting.push(pc);
                        Op::Block {
                            kind,
                            params: s.block_params(*blockty)?,
                            end: usize::MAX,
                            otherwise: None,
                        }
                    }
                    O::Else => {
                        let begin = *nesting.last().context("else")?;
                        if let Op::Block { otherwise, .. } = &mut ops[begin] {
                            *otherwise = Some(pc);
                        }
                        Op::Else
                    }
                    O::End => {
                        if let Some(begin) = nesting.pop() {
                            if let Op::Block { end, .. } = &mut ops[begin] {
                                *end = pc;
                            }
                        }
                        Op::End
                    }
                    O::Br { relative_depth } => Op::Br {
                        depth: *relative_depth,
                    },
                    O::BrIf { relative_depth } => Op::BrIf {
                        depth: *relative_depth,
                    },
                    O::BrTable { targets } => Op::BrTable {
                        targets: targets
                            .targets()
                            .collect::<std::result::Result<Vec<_>, _>>()?,
                        default: targets.default(),
                    },
                    O::Return | O::Unreachable => Op::Stop,
                    O::LocalGet { local_index } => Op::Get {
                        index: *local_index,
                    },
                    O::LocalSet { local_index } | O::LocalTee { local_index } => Op::Set {
                        index: *local_index,
                    },
                    _ => Op::Other,
                };
                v.op(offset, &op)?;
                ops.push(item);
            }
            alloc = v.into_allocations();
            let union = liveness(&ops, locals.len(), &sites)?;
            functions.insert(
                idx,
                Func {
                    locals,
                    ops,
                    sites,
                    union,
                },
            );
        }
    }
    Ok(functions)
}
