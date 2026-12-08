//! Decode only the captured functions and their active structured regions.
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeMap;
use wasmparser::{FunctionBody, Operator};

use crate::index::CaptureRecord;
use crate::types::{I32, ModuleTypes, scalar_type};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RegionKind {
    Root,
    Block,
    Loop,
    If,
    Try,
}

pub(crate) struct Region {
    pub(crate) kind: RegionKind,
    pub(crate) open: usize,
    pub(crate) end: usize,
    pub(crate) otherwise: Option<usize>,
    pub(crate) entry_stack: Vec<u8>,
    pub(crate) base: usize,
    pub(crate) params: Vec<u8>,
}

pub(crate) struct OperatorSpan<'a> {
    pub(crate) op: Operator<'a>,
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) region: Option<usize>,
}

pub(crate) struct ResumeSite {
    pub(crate) pc: usize,
    pub(crate) stack: Vec<u8>,
    pub(crate) results: Vec<u8>,
    pub(crate) path: Vec<usize>,
}

pub(crate) struct Function<'a> {
    pub(crate) ops: Vec<OperatorSpan<'a>>,
    pub(crate) regions: Vec<Region>,
    pub(crate) locals: Vec<u8>,
    pub(crate) results: Vec<u8>,
    pub(crate) sites: BTreeMap<u32, ResumeSite>,
    pub(crate) bytes: &'a [u8],
}

pub(crate) fn analyze<'a>(
    types: &ModuleTypes,
    body: FunctionBody<'a>,
    function: u32,
    offsets: &BTreeMap<usize, u32>,
    record: &CaptureRecord,
    bytes: &'a [u8],
) -> Result<Function<'a>> {
    let (mut locals, results) = types.function_signature(function).clone();
    for local in body.get_locals_reader()? {
        let (count, ty) = local?;
        locals.extend(std::iter::repeat_n(scalar_type(ty)?, count as usize));
    }

    let mut regions = vec![Region {
        kind: RegionKind::Root,
        open: 0,
        end: 0,
        otherwise: None,
        entry_stack: vec![],
        base: 0,
        params: vec![],
    }];
    let mut path = vec![0];
    let mut sites = BTreeMap::new();
    let mut ops: Vec<OperatorSpan> = vec![];
    let mut reader = body.get_operators_reader()?;

    while !reader.eof() {
        let start = reader.original_position();
        let offset = start - body.range().start;
        let pc = ops.len();

        // A resume site begins immediately after its potentially forking call.
        if let Some(&site) = offsets.get(&offset) {
            let previous = &ops.last().context("resume before call")?.op;
            let returned = match previous {
                Operator::Call { function_index } => {
                    types.function_signature(*function_index).1.clone()
                }
                Operator::CallIndirect { type_index, .. } => {
                    types.signatures[*type_index as usize].1.clone()
                }
                _ => bail!("resume offset not after call {previous:?}"),
            };
            let mut stack = record
                .site_carries
                .get(&(site as usize))
                .cloned()
                .unwrap_or_default();
            stack.extend(&returned);
            sites.insert(
                site,
                ResumeSite {
                    pc,
                    stack,
                    results: returned,
                    path: path.clone(),
                },
            );
        }

        let op = reader.read()?;
        let end = reader.original_position();
        let mut region = None;
        let opener = match &op {
            Operator::Block { blockty } => Some((RegionKind::Block, *blockty)),
            Operator::Loop { blockty } => Some((RegionKind::Loop, *blockty)),
            Operator::If { blockty } => Some((RegionKind::If, *blockty)),
            Operator::TryTable { try_table } => Some((RegionKind::Try, try_table.ty)),
            _ => None,
        };

        if let Some((kind, block_type)) = opener {
            let (params, _) = types.block_signature(block_type)?;
            // Preserve values below the control region's operand-stack base.
            let mut entry_stack = record
                .region_carries
                .get(&offset)
                .cloned()
                .unwrap_or_default();
            let base = entry_stack.len();
            entry_stack.extend(&params);
            if kind == RegionKind::If {
                entry_stack.push(I32);
            }

            let id = regions.len();
            regions.push(Region {
                kind,
                open: pc,
                end: 0,
                otherwise: None,
                entry_stack,
                base,
                params,
            });
            path.push(id);
            region = Some(id);
        } else if matches!(op, Operator::Else) {
            regions[*path.last().context("else without region")?].otherwise = Some(pc);
        } else if matches!(op, Operator::End) {
            regions[path.pop().context("end without region")?].end = pc;
        }
        ops.push(OperatorSpan {
            op,
            start,
            end,
            region,
        });
    }
    ensure!(
        path.is_empty() && sites.len() == offsets.len(),
        "resume site/region mismatch"
    );
    Ok(Function {
        ops,
        regions,
        locals,
        results,
        sites,
        bytes,
    })
}
