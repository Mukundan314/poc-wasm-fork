use anyhow::{Context, Result, bail};

// The two consumers are the compact capture index and the Wasm section editor.
pub(crate) struct Reader<'a> {
    pub(crate) bytes: &'a [u8],
    pub(crate) position: usize,
}

impl Reader<'_> {
    pub(crate) fn byte(&mut self) -> Result<u8> {
        let byte = *self.bytes.get(self.position).context("truncated binary")?;
        self.position += 1;
        Ok(byte)
    }

    pub(crate) fn u32(&mut self) -> Result<u32> {
        let mut result = 0;
        for shift in (0..35).step_by(7) {
            let byte = self.byte()?;
            result |= u32::from(byte & 127) << shift;
            if byte < 128 {
                return Ok(result);
            }
        }
        bail!("invalid unsigned LEB128")
    }
}
