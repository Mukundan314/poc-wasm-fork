//! DRC2: the compact contract between the AOT pass and the continuation transpiler.
use crate::scan::Scan;
use wasm_encoder::Encode;

pub(crate) struct CaptureRecord {
    pub(crate) function_id: u32,
    pub(crate) captured_locals: Vec<u32>,
    pub(crate) spill_slots: Vec<(usize, u8, u32)>,
    pub(crate) resume_offsets: Vec<usize>,
    pub(crate) site_carries: Vec<(usize, Vec<u8>)>,
    pub(crate) region_carries: Vec<(usize, Vec<u8>)>,
}

fn write_deltas(values: impl IntoIterator<Item = u32>, output: &mut Vec<u8>) {
    let mut previous = 0;
    for value in values {
        (value - previous).encode(output);
        previous = value;
    }
}

fn write_shapes(shapes: &[(usize, Vec<u8>)], output: &mut Vec<u8>) {
    (shapes.len() as u32).encode(output);
    let mut previous = 0;
    for (index, shape) in shapes {
        ((*index - previous) as u32).encode(output);
        previous = *index;
        (shape.len() as u32).encode(output);
        // Four scalar types fit in two bits each.
        for chunk in shape.chunks(4) {
            let mut packed = 0;
            for (i, ty) in chunk.iter().enumerate() {
                packed |= (0x7f - ty) << (2 * i);
            }
            output.push(packed);
        }
    }
}

pub(crate) fn encode(records: &[CaptureRecord], scan: &Scan) -> Vec<u8> {
    let mut output = b"DRC2".to_vec();

    // Process state layout, also consumed by the JavaScript runtime.
    scan.imports.encode(&mut output);
    scan.tables.encode(&mut output);
    (scan.globals.len() as u32).encode(&mut output);
    for &(ty, mutable) in &scan.globals {
        output.push(ty);
        output.push(mutable as u8);
    }

    (records.len() as u32).encode(&mut output);
    for record in records {
        record.function_id.encode(&mut output);
        (record.captured_locals.len() as u32).encode(&mut output);
        write_deltas(record.captured_locals.iter().copied(), &mut output);
        (record.spill_slots.len() as u32).encode(&mut output);
        for &(position, ty, local) in &record.spill_slots {
            (position as u32).encode(&mut output);
            output.push(ty);
            local.encode(&mut output);
        }
        (record.resume_offsets.len() as u32).encode(&mut output);
        write_deltas(record.resume_offsets.iter().map(|&x| x as u32), &mut output);
        write_shapes(&record.site_carries, &mut output);
        write_shapes(&record.region_carries, &mut output);
    }
    output
}
