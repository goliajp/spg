//! A database's sequences beyond another state of it, as bytes a log can
//! carry and a recovery can raise them by: no value is handed out twice,
//! whatever became of the statement that drew it.

use alloc::string::String;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_u32};
use crate::{Catalog, StorageError};

impl Catalog {
    /// Each sequence that is past where it stood in `base`, with where it is.
    #[must_use]
    pub fn counters_beyond(&self, base: &Self) -> Vec<u8> {
        let ahead = |name: &String, s: &crate::SequenceDef| {
            let b = base.sequences_all().get(name);
            s.is_called && b.is_none_or(|b| !b.is_called || s.last_value > b.last_value)
        };
        self.encode_counters(|name, s| ahead(name, s))
    }

    /// Every sequence that has handed a value out, with where it is.
    #[must_use]
    pub fn counters_all(&self) -> Vec<u8> {
        self.encode_counters(|_, s| s.is_called)
    }

    fn encode_counters(&self, keep: impl Fn(&String, &crate::SequenceDef) -> bool) -> Vec<u8> {
        let moved: Vec<(&String, i64)> = (self.sequences_all().iter())
            .filter(|(name, s)| keep(name, s))
            .map(|(name, s)| (name, s.last_value))
            .collect();
        let mut out = Vec::new();
        write_u32(
            &mut out,
            u32::try_from(moved.len()).expect("< 4G sequences"),
        );
        for (name, v) in moved {
            write_str(&mut out, name);
            out.extend_from_slice(&v.to_le_bytes());
        }
        out
    }

    /// Raise the sequences to where [`Self::counters_beyond`] wrote them; one
    /// already past that stays where it is.
    pub fn raise_counters(&mut self, bytes: &[u8]) -> Result<(), StorageError> {
        let mut cur = Cursor::new(bytes);
        for _ in 0..cur.read_u32()? {
            let name = cur.read_str()?;
            let v = cur.read_i64()?;
            if let Some(s) = self.sequences.make_mut().get_mut(&name)
                && (!s.is_called || v > s.last_value)
            {
                s.last_value = v;
                s.is_called = true;
            }
        }
        Ok(())
    }
}
