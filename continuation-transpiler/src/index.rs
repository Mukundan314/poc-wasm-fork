//! Read the DRC2 capture index emitted by the AOT transpiler.
use anyhow::{Result, bail, ensure};
use std::collections::{BTreeMap, BTreeSet};
use wasmparser::{Parser, Payload};

use crate::binary::Reader;

pub(crate) struct CaptureRecord {
    pub(crate) captured_locals: Vec<u32>,
    pub(crate) spill_slots: BTreeMap<(usize, u8), u32>,
    pub(crate) resume_offsets: Vec<usize>,
    pub(crate) site_carries: BTreeMap<usize, Vec<u8>>,
    pub(crate) region_carries: BTreeMap<usize, Vec<u8>>,
}

pub(crate) struct CaptureIndex {
    pub(crate) original_imports: u32,
    pub(crate) records: BTreeMap<u32, CaptureRecord>,
}

// Shapes are delta-indexed, and four scalar types fit in one byte.
fn read_shapes(reader: &mut Reader<'_>, keep: bool) -> Result<BTreeMap<usize, Vec<u8>>> {
    let count = reader.u32()?;
    let mut shapes = BTreeMap::new();
    let mut id = 0;
    for _ in 0..count {
        id += reader.u32()? as usize;
        let length = reader.u32()? as usize;
        let mut shape = Vec::new();
        let mut packed = 0;
        for i in 0..length {
            if i % 4 == 0 {
                packed = reader.byte()?;
            }
            if keep {
                shape.push(0x7f - ((packed >> (2 * (i % 4))) & 3));
            }
        }
        if keep {
            shapes.insert(id, shape);
        }
    }
    Ok(shapes)
}

pub(crate) fn read_index(input: &[u8], wanted: &BTreeSet<u32>) -> Result<CaptureIndex> {
    for payload in Parser::new(0).parse_all(input) {
        let Payload::CustomSection(section) = payload? else {
            continue;
        };
        if section.name() != "cold.direct" {
            continue;
        }

        let bytes = section.data();
        ensure!(bytes.starts_with(b"DRC2"), "expected DRC2 capture index");
        let mut reader = Reader { bytes, position: 4 };
        let original_imports = reader.u32()?;
        let _tables = reader.u32()?;
        // Globals and tables are restored by the JavaScript runtime.
        let globals = reader.u32()?;
        for _ in 0..globals {
            reader.byte()?;
            reader.byte()?;
        }

        let count = reader.u32()?;
        let mut records = BTreeMap::new();
        for _ in 0..count {
            let function = reader.u32()?;
            let keep = wanted.contains(&function);

            let mut captured_locals = Vec::new();
            let mut previous = 0;
            for _ in 0..reader.u32()? {
                previous += reader.u32()?;
                if keep {
                    captured_locals.push(previous);
                }
            }

            let mut spill_slots = BTreeMap::new();
            for _ in 0..reader.u32()? {
                let position = reader.u32()? as usize;
                let ty = reader.byte()?;
                let local = reader.u32()?;
                if keep {
                    spill_slots.insert((position, ty), local);
                }
            }

            let mut resume_offsets = Vec::new();
            let mut previous = 0;
            for _ in 0..reader.u32()? {
                previous += reader.u32()? as usize;
                if keep {
                    resume_offsets.push(previous);
                }
            }

            let site_carries = read_shapes(&mut reader, keep)?;
            let region_carries = read_shapes(&mut reader, keep)?;
            if keep {
                records.insert(
                    function,
                    CaptureRecord {
                        captured_locals,
                        spill_slots,
                        resume_offsets,
                        site_carries,
                        region_carries,
                    },
                );
            }
        }

        ensure!(
            reader.position == bytes.len() && records.len() == wanted.len(),
            "incomplete capture index"
        );
        return Ok(CaptureIndex {
            original_imports,
            records,
        });
    }
    bail!("missing capture index")
}
