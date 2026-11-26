//! Element counts in a body: a u16, or past it a marker and a u32.

use alloc::vec::Vec;

use super::{Cursor, write_u16, write_u32};
use crate::StorageError;

/// An array's element count: a u16 below 0xFFFF, else 0xFFFF, the byte
/// [`ELEM_COUNT_EXTENDED`] and a u32. Every array body this is used for
/// starts each element with a null flag (0 or 1), so an older array of
/// exactly 0xFFFF elements, written as a plain u16, is still read as one.
const ELEM_COUNT_EXTENDED: u8 = 0xA5;

/// A tsvector's lexeme count past a u16 is marked as a first lexeme 4 GiB
/// long would be, which no lexeme is.
pub(super) const LEXEME_COUNT_EXTENDED: [u8; 6] = [0xFF; 6];

/// A tsvector whose positions each carry their weight is marked so too,
/// its count then always a u32; an older one has one weight per lexeme.
pub(super) const LEXEMES_WEIGHTED: [u8; 6] = [0xFF, 0xFF, 0xFF, 0xFF, 0xFE, 0xFE];

pub(super) fn write_elem_count(out: &mut Vec<u8>, n: usize) {
    write_marked_count(out, n, &[ELEM_COUNT_EXTENDED]);
}

pub(super) fn write_marked_count(out: &mut Vec<u8>, n: usize, marker: &[u8]) {
    match u16::try_from(n) {
        Ok(short) if short < u16::MAX => write_u16(out, short),
        _ => {
            write_u16(out, u16::MAX);
            out.extend_from_slice(marker);
            write_u32(out, u32::try_from(n).expect("a count fits in u32"));
        }
    }
}

pub(super) const fn elem_count_len(n: usize) -> usize {
    marked_count_len(n, 1)
}

pub(super) const fn marked_count_len(n: usize, marker: usize) -> usize {
    if n < u16::MAX as usize { 2 } else { 6 + marker }
}

impl Cursor<'_> {
    pub(crate) fn read_elem_count(&mut self) -> Result<usize, StorageError> {
        self.read_marked_count(&[ELEM_COUNT_EXTENDED])
    }

    pub(crate) fn read_marked_count(&mut self, marker: &[u8]) -> Result<usize, StorageError> {
        let short = self.read_u16()?;
        if short == u16::MAX && self.buf[self.pos..].starts_with(marker) {
            self.pos += marker.len();
            return Ok(self.read_u32()? as usize);
        }
        Ok(usize::from(short))
    }
}
