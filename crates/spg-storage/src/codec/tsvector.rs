//! A tsvector's body: its lexemes, each with its positions and their
//! weights; one written before positions carried weights is read too.

use alloc::vec::Vec;

use super::counts::{LEXEME_COUNT_EXTENDED, LEXEMES_WEIGHTED};
use super::{Cursor, write_bytes_escaped, write_u16, write_u32};
use crate::{StorageError, TsLexeme, TsPos};

/// Each position is a u16 with its weight in the top two bits, as in PG.
pub(super) fn write_tsvector_body(out: &mut Vec<u8>, lexs: &[TsLexeme]) {
    write_u16(out, u16::MAX);
    out.extend_from_slice(&LEXEMES_WEIGHTED);
    write_u32(out, u32::try_from(lexs.len()).expect("a count fits in u32"));
    for l in lexs {
        write_bytes_escaped(out, l.word.as_bytes());
        let plen = u16::try_from(l.positions.len()).expect("tsvector pos count ≤ 65k");
        out.extend_from_slice(&plen.to_le_bytes());
        for p in &l.positions {
            out.extend_from_slice(&(u16::from(p.weight) << 14 | p.pos).to_le_bytes());
        }
    }
}

impl Cursor<'_> {
    /// A tsvector body `write_tsvector_body` wrote, or an older one.
    pub(crate) fn read_tsvector_body(&mut self) -> Result<Vec<TsLexeme>, StorageError> {
        let weighted = self.buf[self.pos..].starts_with(&[0xFF, 0xFF])
            && self.buf[self.pos + 2..].starts_with(&LEXEMES_WEIGHTED);
        let count = if weighted {
            self.pos += 2 + LEXEMES_WEIGHTED.len();
            self.read_u32()? as usize
        } else {
            self.read_marked_count(&LEXEME_COUNT_EXTENDED)?
        };
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            let word = self.read_str_escaped_v47()?;
            let pos_count = self.read_u16()? as usize;
            let mut words = Vec::with_capacity(pos_count);
            for _ in 0..pos_count {
                words.push(self.read_u16()?);
            }
            // an older lexeme's one weight is each of its positions'
            let weight = if weighted {
                None
            } else {
                Some(self.read_u8()?)
            };
            let positions = (words.into_iter())
                .map(|w| match weight {
                    Some(weight) => TsPos { pos: w, weight },
                    None => TsPos {
                        pos: w & 0x3fff,
                        weight: (w >> 14) as u8,
                    },
                })
                .collect();
            out.push(TsLexeme { word, positions });
        }
        Ok(out)
    }
}
