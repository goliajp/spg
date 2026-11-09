//! A shaped array's body: a header, then the body its elements' plain array
//! has. The header opens with 0xFFFF and a byte no plain array body has
//! there (an element count's 0xFFFF is followed by a null flag, 0 or 1, or
//! by the extended-count marker), so an older body is never read as one.

use alloc::vec::Vec;

use super::{Cursor, write_u16, write_u32};
use crate::{ArrayDim, StorageError};

const SHAPE_MARK: u8 = 0xA6;

pub(super) fn write_header(out: &mut Vec<u8>, dims: &[ArrayDim]) {
    write_u16(out, u16::MAX);
    out.push(SHAPE_MARK);
    out.push(u8::try_from(dims.len()).expect("at most six dimensions"));
    for &(lower, len) in dims {
        out.extend_from_slice(&lower.to_le_bytes());
        write_u32(out, len);
    }
}

pub(super) const fn header_len(dims: usize) -> usize {
    4 + 8 * dims
}

impl Cursor<'_> {
    pub(super) fn at_shape_header(&self) -> bool {
        self.buf[self.pos..].starts_with(&[0xFF, 0xFF, SHAPE_MARK])
    }

    pub(super) fn read_shape_header(&mut self) -> Result<Vec<ArrayDim>, StorageError> {
        self.take(3)?;
        let n = self.read_u8()?;
        (0..n)
            .map(|_| Ok((self.read_i32()?, self.read_u32()?)))
            .collect()
    }
}
