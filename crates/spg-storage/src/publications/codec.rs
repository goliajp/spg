//! How the publications are written into, and read back from, the catalog file.

use alloc::vec::Vec;

use super::{PublicationDef, PublishedActions, PublishedTable};
use crate::codec::{Cursor, write_str, write_u16, write_u32};
use crate::{Catalog, StorageError};

impl Catalog {
    /// Layout: `[u32 n]`, then per publication `[str name][u8 flags][u16
    /// e]([str table] × e)[u16 t]([str table][u8 has cols]([u16 c]([str
    /// col] × c))?[u8 has filter]([str filter])? × t)[u16 s]([str schema] ×
    /// s)`; the flags are all tables, insert, update, delete, truncate, via
    /// root and stored generated columns, from the low bit.
    pub(crate) fn write_publications(&self, out: &mut Vec<u8>) {
        let n16 = |n: usize| u16::try_from(n).expect("≤ 65k members");
        write_u32(
            out,
            u32::try_from(self.publications.len()).expect("≤ 4G publications"),
        );
        for p in self.publications.iter() {
            write_str(out, &p.name);
            let a = p.publish;
            let flags = [
                p.all_tables,
                a.insert,
                a.update,
                a.delete,
                a.truncate,
                p.via_root,
                p.stored_generated,
            ];
            out.push(
                flags
                    .iter()
                    .rev()
                    .fold(0u8, |acc, &b| (acc << 1) | u8::from(b)),
            );
            write_u16(out, n16(p.except.len()));
            for t in &p.except {
                write_str(out, t);
            }
            write_u16(out, n16(p.tables.len()));
            for t in &p.tables {
                write_str(out, &t.table);
                match &t.columns {
                    Some(cols) => {
                        out.push(1);
                        write_u16(out, n16(cols.len()));
                        for c in cols {
                            write_str(out, c);
                        }
                    }
                    None => out.push(0),
                }
                match &t.filter {
                    Some(f) => {
                        out.push(1);
                        write_str(out, f);
                    }
                    None => out.push(0),
                }
            }
            write_u16(out, n16(p.schemas.len()));
            for s in &p.schemas {
                write_str(out, s);
            }
        }
    }

    pub(crate) fn read_publications(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        let list = self.publications.make_mut();
        for _ in 0..cur.read_u32()? {
            let name = cur.read_str()?;
            let flags = cur.read_u8()?;
            let bit = |i: u8| flags & (1 << i) != 0;
            let except = (0..cur.read_u16()?)
                .map(|_| cur.read_str())
                .collect::<Result<_, _>>()?;
            let mut tables = Vec::new();
            for _ in 0..cur.read_u16()? {
                let table = cur.read_str()?;
                let columns = match cur.read_u8()? {
                    0 => None,
                    _ => Some(
                        (0..cur.read_u16()?)
                            .map(|_| cur.read_str())
                            .collect::<Result<_, _>>()?,
                    ),
                };
                let filter = match cur.read_u8()? {
                    0 => None,
                    _ => Some(cur.read_str()?),
                };
                tables.push(PublishedTable {
                    table,
                    columns,
                    filter,
                });
            }
            let schemas = (0..cur.read_u16()?)
                .map(|_| cur.read_str())
                .collect::<Result<_, _>>()?;
            list.push(PublicationDef {
                name,
                all_tables: bit(0),
                except,
                tables,
                schemas,
                publish: PublishedActions {
                    insert: bit(1),
                    update: bit(2),
                    delete: bit(3),
                    truncate: bit(4),
                },
                via_root: bit(5),
                stored_generated: bit(6),
            });
        }
        Ok(())
    }
}
