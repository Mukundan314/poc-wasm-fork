//! Append new native functions without rewriting the original module bodies.
use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;
use wasm_encoder::Encode;

use crate::binary::Reader;
use crate::emit::Continuation;
use crate::types::ModuleTypes;

pub(crate) fn append(
    input: &[u8],
    types: &ModuleTypes,
    original_type_count: usize,
    continuations: Vec<Continuation>,
) -> Result<Vec<u8>> {
    let mut type_bytes = Vec::new();
    let mut function_bytes = Vec::new();
    let mut export_bytes = Vec::new();
    let mut code_bytes = Vec::new();

    for (params, results) in &types.signatures[original_type_count..] {
        type_bytes.push(0x60);
        (params.len() as u32).encode(&mut type_bytes);
        type_bytes.extend(params);
        (results.len() as u32).encode(&mut type_bytes);
        type_bytes.extend(results);
    }

    let count = continuations.len() as u32;
    for (i, continuation) in continuations.into_iter().enumerate() {
        continuation.type_id.encode(&mut function_bytes);
        continuation.name.as_str().encode(&mut export_bytes);
        export_bytes.push(0); // function export
        ((types.function_types.len() + i) as u32).encode(&mut export_bytes);
        continuation.body.encode(&mut code_bytes);
    }

    ensure!(input.len() >= 8, "truncated module");
    let mut output = Vec::with_capacity(
        input.len() + code_bytes.len() + type_bytes.len() + export_bytes.len() + 128,
    );
    output.extend(&input[..8]);
    let mut reader = Reader {
        bytes: input,
        position: 8,
    };
    let mut seen = BTreeSet::new();

    while reader.position < input.len() {
        let start = reader.position;
        let id = reader.byte()?;
        let size = reader.u32()? as usize;
        let end = reader
            .position
            .checked_add(size)
            .context("section size overflow")?;
        ensure!(end <= input.len(), "truncated module section");

        let addition = match id {
            1 => Some((
                (types.signatures.len() - original_type_count) as u32,
                &type_bytes,
            )),
            3 => Some((count, &function_bytes)),
            7 => Some((count, &export_bytes)),
            10 => Some((count, &code_bytes)),
            _ => None,
        };

        if let Some((added_count, bytes)) = addition {
            seen.insert(id);
            let old_count = reader.u32()?;
            ensure!(reader.position <= end, "invalid section count");
            let mut encoded_count = Vec::new();
            (old_count + added_count).encode(&mut encoded_count);
            output.push(id);
            ((encoded_count.len() + end - reader.position + bytes.len()) as u32)
                .encode(&mut output);
            output.extend(&encoded_count);
            output.extend(&input[reader.position..end]);
            output.extend(bytes);
        } else {
            output.extend(&input[start..end]);
        }
        reader.position = end;
    }

    ensure!(
        seen == BTreeSet::from([1, 3, 7, 10]),
        "missing original vector section"
    );
    Ok(output)
}
