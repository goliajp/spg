//! What a table declares about its columns and CHECK constraints beyond
//! what it inherits (FILE_VERSION 112+).
//!
//! Sparse: only a table with something to say is written, as its key,
//! then `(position, flags)` for each such column and each such CHECK.
//! Column flags: 1 the column is declared as well as inherited, 2 its NOT
//! NULL is, 4 its NOT NULL has a kept name, 8 it has a user collation's
//! OID, 16 a statistics target, 64 a storage, 128 a compression (each
//! written after the flags, in that order), 32 its NOT NULL is `NO
//! INHERIT`. CHECK flags: 1 `NO INHERIT`, 2 declared as well as inherited.
//! Then the columns `DROP COLUMN` removed: `(attnum, type, collation)`.
//! An older catalog has none of either: a child declared nothing its
//! parents have, and every column number was its position.

use alloc::vec::Vec;

use crate::codec::{Cursor, write_data_type, write_str, write_u16, write_u32};
use crate::{Catalog, CheckConstraint, ColumnSchema, StorageError};

fn column_flags(c: &ColumnSchema) -> u8 {
    u8::from(c.declared_locally)
        | (u8::from(c.not_null_declared_locally) << 1)
        | (u8::from(c.not_null_name.is_some()) << 2)
        | (u8::from(c.collation_oid.is_some()) << 3)
        | (u8::from(c.stattarget.is_some()) << 4)
        | (u8::from(c.not_null_no_inherit) << 5)
        | (u8::from(c.storage.is_some()) << 6)
        | (u8::from(c.compression.is_some()) << 7)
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
                (s, cols, checks)
            })
            .filter(|(s, cols, checks)| {
                !cols.is_empty() || !checks.is_empty() || !s.dropped_columns.is_empty()
            })
            .collect();
        write_u32(out, u32::try_from(tables.len()).expect("≤ 4G tables"));
        for (schema, cols, checks) in tables {
            let (key, columns) = (schema.name.as_str(), &schema.columns);
            write_str(out, key);
            write_u16(out, u16::try_from(cols.len()).expect("≤ 65k per table"));
            for (i, f) in &cols {
                write_u16(out, *i);
                out.push(*f);
                let c = &columns[usize::from(*i)];
                if let Some(name) = &c.not_null_name {
                    write_str(out, name);
                }
                if let Some(oid) = c.collation_oid {
                    write_u32(out, oid);
                }
                if let Some(target) = c.stattarget {
                    write_u16(out, target.cast_unsigned());
                }
                out.extend(c.storage);
                out.extend(c.compression);
            }
            write_flagged(out, &checks);
            let dropped = &schema.dropped_columns;
            write_u16(out, u16::try_from(dropped.len()).expect("≤ 65k per table"));
            for d in dropped {
                write_u16(out, d.attnum);
                write_data_type(out, d.ty);
                match &d.collation_name {
                    Some(n) => {
                        out.push(1);
                        write_str(out, n);
                    }
                    None => out.push(0),
                }
            }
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
                let collation = if f & 8 != 0 {
                    Some(cur.read_u32()?)
                } else {
                    None
                };
                let target = if f & 16 != 0 {
                    Some(cur.read_u16()?.cast_signed())
                } else {
                    None
                };
                let storage = (f & 64 != 0).then(|| cur.read_u8()).transpose()?;
                let compression = (f & 128 != 0).then(|| cur.read_u8()).transpose()?;
                cols.push((i, f, name, collation, (target, storage, compression)));
            }
            let checks = read_flagged(cur)?;
            let mut dropped = Vec::new();
            for _ in 0..cur.read_u16()? {
                let attnum = cur.read_u16()?;
                let ty = cur.read_data_type()?;
                let collation_name = match cur.read_u8()? {
                    0 => None,
                    _ => Some(cur.read_str()?),
                };
                dropped.push(crate::DroppedColumn {
                    attnum,
                    ty,
                    collation_name,
                });
            }
            let corrupt = |what: &str, i: usize| {
                StorageError::Corrupt(alloc::format!(
                    "declared appendix: {what} {i} not in {key:?}"
                ))
            };
            let Some(t) = self.get_by_key_mut(&key) else {
                return Err(corrupt("table", 0));
            };
            let schema = t.schema_mut();
            schema.dropped_columns = dropped;
            for (i, f, name, collation, (target, storage, compression)) in cols {
                let c = schema
                    .columns
                    .get_mut(i)
                    .ok_or_else(|| corrupt("column", i))?;
                c.declared_locally = f & 1 != 0;
                c.not_null_declared_locally = f & 2 != 0;
                c.not_null_name = name;
                c.collation_oid = collation;
                c.stattarget = target;
                c.storage = storage;
                c.compression = compression;
                c.not_null_no_inherit = f & 32 != 0;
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
