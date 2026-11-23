//! A table's partition role on disk: `None` is the single tag byte 0, then
//! one tag per role. A RANGE child is tag 8 (one bound per key column,
//! FILE_VERSION 137+) or, written before it, tag 2 (a single key column).

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::{Cursor, write_str, write_u16};
use crate::{PartitionBound, PartitionKind, PartitionRole, StorageError};

/// The first version whose RANGE children hold one bound per key column.
pub(crate) const MULTI_COLUMN_RANGE_VERSION: u8 = 137;

/// Serialize a `TableSchema.partition_role` as a writer of `version` would.
pub(crate) fn write_partition_role(out: &mut Vec<u8>, role: Option<&PartitionRole>, version: u8) {
    match role {
        None => out.push(0),
        Some(PartitionRole::Parent {
            kind,
            key_column_positions,
            index_template_sources,
        }) => {
            out.push(1);
            out.push(match kind {
                PartitionKind::Range => 0,
                PartitionKind::List => 1,
                PartitionKind::Hash => 2,
            });
            write_u16(out, count(key_column_positions.len()));
            for &pos in key_column_positions {
                write_u16(out, u16::try_from(pos).expect("≤ 65k columns/table"));
            }
            write_u16(out, count(index_template_sources.len()));
            for src in index_template_sources {
                write_str(out, src.as_str());
            }
        }
        // an older writer held one key column's bounds
        Some(PartitionRole::Range {
            parent_name,
            lower,
            upper,
        }) if version < MULTI_COLUMN_RANGE_VERSION => {
            out.push(2);
            write_str(out, parent_name.as_str());
            write_partition_bound(out, &lower[0]);
            write_partition_bound(out, &upper[0]);
        }
        Some(PartitionRole::Range {
            parent_name,
            lower,
            upper,
        }) => {
            out.push(8);
            write_str(out, parent_name.as_str());
            write_u16(out, count(lower.len()));
            for b in lower.iter().chain(upper) {
                write_partition_bound(out, b);
            }
        }
        Some(PartitionRole::Default { parent_name }) => {
            out.push(3);
            write_str(out, parent_name.as_str());
        }
        Some(PartitionRole::List {
            parent_name,
            values,
        }) => {
            out.push(4);
            write_str(out, parent_name.as_str());
            write_u16(out, count(values.len()));
            for v in values {
                write_partition_bound(out, v);
            }
        }
        // tag 5 placed by FNV-1a, 7 by PostgreSQL's hash
        Some(PartitionRole::Hash {
            parent_name,
            modulus,
            remainder,
            pg_placed,
        }) => {
            out.push(if *pg_placed { 7 } else { 5 });
            write_str(out, parent_name.as_str());
            out.extend_from_slice(&modulus.to_le_bytes());
            out.extend_from_slice(&remainder.to_le_bytes());
        }
        // a parent's position in the list is pg_inherits.inhseqno
        Some(PartitionRole::Inherits { parent_names }) => {
            out.push(6);
            write_u16(out, count(parent_names.len()));
            for n in parent_names {
                write_str(out, n);
            }
        }
    }
}

fn count(n: usize) -> u16 {
    u16::try_from(n).expect("≤ 65k partition entries")
}

fn write_partition_bound(out: &mut Vec<u8>, bound: &PartitionBound) {
    match bound {
        PartitionBound::MinValue => out.push(0),
        PartitionBound::MaxValue => out.push(1),
        PartitionBound::TimestampTz(micros) => {
            out.push(2);
            out.extend_from_slice(&micros.to_le_bytes());
        }
        PartitionBound::BigInt(n) => {
            out.push(3);
            out.extend_from_slice(&n.to_le_bytes());
        }
        PartitionBound::Int(n) => {
            out.push(4);
            out.extend_from_slice(&n.to_le_bytes());
        }
        PartitionBound::SmallInt(n) => {
            out.push(5);
            out.extend_from_slice(&n.to_le_bytes());
        }
        PartitionBound::Date(days) => {
            out.push(6);
            out.extend_from_slice(&days.to_le_bytes());
        }
        PartitionBound::Text(s) => {
            out.push(7);
            let bytes = s.as_bytes();
            out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(bytes);
        }
        PartitionBound::Null => out.push(8),
        PartitionBound::Value(v) => {
            out.push(9);
            crate::codec::write_value(out, v);
        }
    }
}

pub(crate) fn read_partition_role(
    cur: &mut Cursor<'_>,
) -> Result<Option<PartitionRole>, StorageError> {
    let tag = cur.read_u8()?;
    Ok(Some(match tag {
        0 => return Ok(None),
        1 => {
            let kind = match cur.read_u8()? {
                0 => PartitionKind::Range,
                1 => PartitionKind::List,
                2 => PartitionKind::Hash,
                other => {
                    return Err(StorageError::Corrupt(format!(
                        "partition_role Parent: unknown kind tag {other}"
                    )));
                }
            };
            let key_count = cur.read_u16()? as usize;
            let mut key_column_positions = Vec::with_capacity(key_count);
            for _ in 0..key_count {
                key_column_positions.push(cur.read_u16()? as usize);
            }
            let tmpl_count = cur.read_u16()? as usize;
            let mut index_template_sources = Vec::with_capacity(tmpl_count);
            for _ in 0..tmpl_count {
                index_template_sources.push(cur.read_str()?);
            }
            PartitionRole::Parent {
                kind,
                key_column_positions,
                index_template_sources,
            }
        }
        2 => PartitionRole::Range {
            parent_name: cur.read_str()?,
            lower: alloc::vec![read_partition_bound(cur)?],
            upper: alloc::vec![read_partition_bound(cur)?],
        },
        8 => {
            let parent_name = cur.read_str()?;
            let n = cur.read_u16()? as usize;
            PartitionRole::Range {
                parent_name,
                lower: read_bounds(cur, n)?,
                upper: read_bounds(cur, n)?,
            }
        }
        3 => PartitionRole::Default {
            parent_name: cur.read_str()?,
        },
        4 => {
            let parent_name = cur.read_str()?;
            let n = cur.read_u16()? as usize;
            PartitionRole::List {
                parent_name,
                values: read_bounds(cur, n)?,
            }
        }
        tag @ (5 | 7) => PartitionRole::Hash {
            parent_name: cur.read_str()?,
            modulus: cur.read_u32()?,
            remainder: cur.read_u32()?,
            pg_placed: tag == 7,
        },
        6 => {
            let n = cur.read_u16()? as usize;
            let mut parent_names = Vec::with_capacity(n);
            for _ in 0..n {
                parent_names.push(cur.read_str()?);
            }
            PartitionRole::Inherits { parent_names }
        }
        other => {
            return Err(StorageError::Corrupt(format!(
                "partition_role: unknown role tag {other}"
            )));
        }
    }))
}

fn read_bounds(cur: &mut Cursor<'_>, n: usize) -> Result<Vec<PartitionBound>, StorageError> {
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        out.push(read_partition_bound(cur)?);
    }
    Ok(out)
}

fn read_partition_bound(cur: &mut Cursor<'_>) -> Result<PartitionBound, StorageError> {
    Ok(match cur.read_u8()? {
        0 => PartitionBound::MinValue,
        1 => PartitionBound::MaxValue,
        2 => PartitionBound::TimestampTz(cur.read_i64()?),
        3 => PartitionBound::BigInt(cur.read_i64()?),
        4 => PartitionBound::Int(cur.read_i32()?),
        5 => PartitionBound::SmallInt(cur.read_i16()?),
        6 => PartitionBound::Date(cur.read_i32()?),
        7 => {
            let len = cur.read_u32()? as usize;
            let bytes = cur.read_bytes(len)?;
            PartitionBound::Text(String::from_utf8(bytes).map_err(|e| {
                StorageError::Corrupt(format!("partition_bound Text: invalid UTF-8: {e}"))
            })?)
        }
        8 => PartitionBound::Null,
        9 => PartitionBound::Value(cur.read_value()?),
        other => {
            return Err(StorageError::Corrupt(format!(
                "partition_bound: unknown tag {other}"
            )));
        }
    })
}
