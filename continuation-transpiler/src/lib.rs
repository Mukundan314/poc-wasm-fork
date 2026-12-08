//! Generate only the captured continuations from retained instrumented Wasm.
use anyhow::{Context, Result, bail, ensure};
use std::collections::{BTreeMap, BTreeSet};
use wasmparser::{Parser, Payload, TypeRef};

mod append;
mod binary;
mod emit;
#[cfg(target_arch = "wasm32")]
mod ffi;
mod function;
mod index;
mod types;

/// Given original function IDs and capture-site ordinals (leaf to root), emit
/// a combined module containing one continuation per distinct requested site.
pub fn transpile(input: &[u8], sites: &[(u32, u32)]) -> Result<Vec<u8>> {
    let mut requested: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    for &(function, site) in sites {
        requested.entry(function).or_default().insert(site);
    }
    ensure!(!requested.is_empty(), "no requested continuations");

    let ids = requested.keys().copied().collect();
    let index = index::read_index(input, &ids)?;
    let mut types = types::ModuleTypes::default();
    let mut active = Vec::new();

    // The AOT pass inserted three function imports after the original imports.
    // Capture records identify the original (pre-instrumentation) function IDs.
    let mut actual_function = index.original_imports + 3;

    for payload in Parser::new(0).parse_all(input) {
        match payload? {
            Payload::TypeSection(section) => {
                for ty in section.into_iter_err_on_gc_types() {
                    let ty = ty?;
                    types.add_original(ty.params(), ty.results())?;
                }
            }
            Payload::ImportSection(section) => {
                for import in section.into_imports() {
                    match import?.ty {
                        TypeRef::Func(ty) => types.function_types.push(ty),
                        TypeRef::Tag(_) => {}
                        _ => bail!("unsupported import"),
                    }
                }
            }
            Payload::FunctionSection(section) => {
                for ty in section {
                    types.function_types.push(ty?);
                }
            }
            Payload::CodeSectionEntry(body) => {
                let function = actual_function;
                actual_function += 1;
                let original_id = function - 3;

                // No operator decoding for other functions.
                let Some(wanted) = requested.get(&original_id) else {
                    continue;
                };
                let record = &index.records[&original_id];
                let offsets = wanted
                    .iter()
                    .map(|&site| {
                        let offset = *record
                            .resume_offsets
                            .get(site as usize)
                            .context("site index out of range")?;
                        Ok((offset, site))
                    })
                    .collect::<Result<BTreeMap<_, _>>>()?;
                let analyzed = function::analyze(&types, body, function, &offsets, record, input)
                    .with_context(|| format!("analyze function {original_id}"))?;
                active.push((original_id, analyzed));
            }
            _ => {}
        }
    }

    let old_types = types.signatures.len();
    let mut generated = Vec::new();
    for (original_id, function) in &active {
        let record = &index.records[original_id];
        for &site in &requested[original_id] {
            generated.push(
                emit::emit_continuation(&mut types, function, record, *original_id, site)
                    .with_context(|| format!("generate function {original_id} site {site}"))?,
            );
        }
    }
    ensure!(
        generated.len() == requested.values().map(BTreeSet::len).sum(),
        "missing continuation functions"
    );
    append::append(input, &types, old_types, generated)
}
