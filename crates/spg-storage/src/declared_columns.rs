//! What a table declares about its columns and CHECK constraints beyond
//! what it inherits (FILE_VERSION 112+).
//!
//! Sparse: only a table with something to say is written, as its key,
//! then `(position, flags)` for each such column and each such CHECK.
//! Column flags: 1 the column is declared as well as inherited, 2 its NOT
//! NULL is, 4 its NOT NULL has a kept name (written after the flags). CHECK flags: 1 `NO INHERIT`, 2 declared as well as inherited.
//! An older catalog has none, which is what `CREATE TABLE … INHERITS`
//! gives a child that declares nothing its parents have.

use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_u16, write_u32};
use crate::{Catalog, CheckConstraint, ColumnSchema, StorageError};

fn column_flags(c: &ColumnSchema) -> u8 {
    u8::from(c.declared_locally)
        | (u8::from(c.not_null_declared_locally) << 1)
        | (u8::from(c.not_null_name.is_some()) << 2)
}

fn check_flags(c: &CheckConstraint) -> u8 {
    u8::from(c.no_inherit) | (u8::from(c.declared_locally) << 1)
}

fn flagged<T>(items: &[T], flags: impl Fn(&T) -> u8) -> Vec<(u16, u8)> {
    items
        .iter()
        .enumerate()
        .map(|(i, x)| (u16::try_from(i).expect("≤ 65k per table"), flags(x)))
        .filter(|(_, f)| *f != 0)
        .collect()
}

fn write_flagged(out: &mut Vec<u8>, at: &[(u16, u8)]) {
    write_u16(out, u16::try_from(at.len()).expect("≤ 65k per table"));
    for (i, f) in at {
        write_u16(out, *i);
        out.push(*f);
    }
}

fn read_flagged(cur: &mut Cursor) -> Result<Vec<(usize, u8)>, StorageError> {
    let n = cur.read_u16()?;
    (0..n)
        .map(|_| Ok((usize::from(cur.read_u16()?), cur.read_u8()?)))
        .collect()
}

impl Catalog {
    pub(crate) fn write_declared_columns(&self, out: &mut Vec<u8>) {
        let tables: Vec<_> = self
            .iter_tables()
            .map(|t| {
                let s = t.schema();
                let cols = flagged(&s.columns, column_flags);
                let checks = flagged(&s.checks, check_flags);
                (s.name.as_str(), &s.columns, cols, checks)
            })
            .filter(|(_, _, cols, checks)| !cols.is_empty() || !checks.is_empty())
            .collect();
        write_u32(out, u32::try_from(tables.len()).expect("≤ 4G tables"));
        for (key, columns, cols, checks) in tables {
            write_str(out, key);
            write_u16(out, u16::try_from(cols.len()).expect("≤ 65k per table"));
            for (i, f) in &cols {
                write_u16(out, *i);
                out.push(*f);
                if let Some(name) = &columns[usize::from(*i)].not_null_name {
                    write_str(out, name);
                }
            }
            write_flagged(out, &checks);
        }
    }

    pub(crate) fn read_declared_columns(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        for _ in 0..cur.read_u32()? {
            let key = cur.read_str()?;
            let mut cols = Vec::new();
            for _ in 0..cur.read_u16()? {
                let (i, f) = (usize::from(cur.read_u16()?), cur.read_u8()?);
                let name = if f & 4 != 0 {
                    Some(cur.read_str()?)
                } else {
                    None
                };
                cols.push((i, f, name));
            }
            let checks = read_flagged(cur)?;
            let corrupt = |what: &str, i: usize| {
                StorageError::Corrupt(alloc::format!(
                    "declared appendix: {what} {i} not in {key:?}"
                ))
            };
            let Some(t) = self.get_by_key_mut(&key) else {
                return Err(corrupt("table", 0));
            };
            let schema = t.schema_mut();
            for (i, f, name) in cols {
                let c = schema
                    .columns
                    .get_mut(i)
                    .ok_or_else(|| corrupt("column", i))?;
                c.declared_locally = f & 1 != 0;
                c.not_null_declared_locally = f & 2 != 0;
                c.not_null_name = name;
            }
            for (i, f) in checks {
                let c = schema
                    .checks
                    .get_mut(i)
                    .ok_or_else(|| corrupt("check", i))?;
                c.no_inherit = f & 1 != 0;
                c.declared_locally = f & 2 != 0;
            }
        }
        Ok(())
    }
}
