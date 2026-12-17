//! MySQL's `CHECKSUM TABLE`: the sum, modulo 2^32, of a CRC-32 of each row
//! as MySQL 9.7.4 lays it out in its row buffer (measured, `1` in an INT
//! column is 3459908756): a bit for every column that may be NULL, then
//! each column's value. The order of the rows does not matter, and a column
//! that is NULL adds its constant DEFAULT, or the zero of its type. A table
//! with something MySQL has no such bytes for is refused, not given a
//! number MySQL would not give.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::MaintainedRelation;
use spg_storage::{ColumnSchema, MysqlOrigin, ResultKind, Row, Table, Value};

use super::mysql::{MysqlTarget, TargetKind};
use crate::mysql_truncation::note_error;
use crate::{CancelToken, Engine, EngineError, QueryResult};

mod field;
mod json;

/// A column that is NULL in a row, as the bytes it adds.
type Absent = Vec<u8>;

impl Engine {
    /// One row per written name; a name that is no base table has no
    /// checksum, and an error in the diagnostics area.
    pub(crate) fn mysql_checksum(
        &self,
        targets: &[MaintainedRelation],
        quick: bool,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let mut rows = Vec::with_capacity(targets.len());
        for target in targets {
            let t = self.mysql_target(&target.name);
            let sum = match self.mysql_unchecksummed(&target.name, &t) {
                Some((code, message)) => {
                    note_error(code, &message);
                    None
                }
                // no SPG table keeps a checksum up to date, as no InnoDB one does
                None if quick => None,
                None => Some(self.table_checksum(&t, cancel)?),
            };
            let sum = sum.map_or(Value::Null, |n| Value::BigInt(i64::from(n)));
            rows.push(Row::new(alloc::vec![Value::text(t.label), sum]));
        }
        let mut sums = ColumnSchema::new("Checksum", spg_storage::DataType::BigInt, true);
        sums.result_kind = ResultKind::Computed;
        sums.mysql_len = Some(22);
        sums.mysql_origin = Some(alloc::boxed::Box::new(MysqlOrigin::default()));
        let columns = alloc::vec![super::mysql::text_column("Table", 0xfd, 1536), sums];
        Ok(QueryResult::Rows { columns, rows })
    }

    /// The condition for a name that has no checksum.
    fn mysql_unchecksummed(&self, name: &str, t: &MysqlTarget) -> Option<(u16, String)> {
        if let Some(message) = self.mysql_unlocked(name, false) {
            return Some((1100, message));
        }
        let code = match &t.kind {
            TargetKind::Table(_) => return None,
            TargetKind::NoDatabase => 1049,
            TargetKind::View | TargetKind::System => 1347,
            TargetKind::Missing => 1146,
        };
        Some((code, t.refusal()))
    }

    fn table_checksum(&self, t: &MysqlTarget, cancel: CancelToken<'_>) -> Result<u32, EngineError> {
        let TargetKind::Table(keys) = &t.kind else {
            return Ok(0);
        };
        let unknown = |what: &str| {
            EngineError::Unsupported(alloc::format!(
                "CHECKSUM TABLE is not supported for '{}': {what} has no MySQL row format",
                t.label
            ))
        };
        let of_column = |name: &str| unknown(&alloc::format!("column '{name}'"));
        let cat = self.active_catalog();
        let snapshot = self.current_snapshot();
        let parent = keys.last().and_then(|k| cat.get_by_key(k));
        if let Some(table) = parent {
            self.acl_require_usage(&table.schema().name)?;
        }
        let mut sum = 0u32;
        for table in keys.iter().filter_map(|k| cat.get_by_key(k)) {
            let schema = table.schema();
            // the number would tell of rows the policies hide
            if self.rls_binds(schema) {
                return Err(self.relation_denied(&schema.name, spg_storage::priv_bits::SELECT));
            }
            if table.indices().iter().any(|i| i.expression.is_some()) {
                return Err(unknown("a functional index's hidden column"));
            }
            if !names(table).eq(parent.iter().flat_map(|t| names(t))) {
                return Err(unknown("a partition with its columns in another order"));
            }
            let layout = Layout::of(table).map_err(of_column)?;
            let cold = self.iter_cold_rows_of_table(table);
            let hot = table.scan_visible(&snapshot).map(|(_, row)| row);
            for (n, row) in hot.chain(&cold).enumerate() {
                if n % 1024 == 0 {
                    cancel.check()?;
                }
                sum = sum.wrapping_add(layout.crc(row).map_err(of_column)?);
            }
        }
        Ok(sum)
    }
}

fn names(table: &Table) -> impl Iterator<Item = &str> {
    table.schema().columns.iter().map(|c| c.name.as_str())
}

/// A table's columns, each with what it adds when it is NULL.
struct Layout<'a> {
    columns: Vec<(&'a ColumnSchema, Absent)>,
    /// A table whose rows all have one length starts them with a set bit.
    fixed: bool,
}

impl<'a> Layout<'a> {
    /// `Err` names the column that has no such bytes.
    fn of(table: &'a Table) -> Result<Self, &'a str> {
        let all = &table.schema().columns;
        let mut columns = Vec::with_capacity(all.len());
        for c in all {
            columns.push((c, absent(c).ok_or(c.name.as_str())?));
        }
        Ok(Self {
            columns,
            fixed: !all.iter().any(field::is_variable),
        })
    }

    fn crc(&self, row: &Row<'_>) -> Result<u32, &'a str> {
        let mut bytes = self.null_bytes(row);
        for ((col, absent), v) in self.columns.iter().zip(&row.values) {
            if matches!(v, Value::Null) {
                bytes.extend_from_slice(absent);
            } else {
                field::value(col, v, &mut bytes).ok_or(col.name.as_str())?;
            }
        }
        Ok(spg_crypto::crc32::crc32(&bytes))
    }

    /// A bit per column that may be NULL, set when it is, the first in the
    /// lowest place; the places left over are set, and the last byte is 0xff
    /// when none is left over.
    fn null_bytes(&self, row: &Row<'_>) -> Vec<u8> {
        let nullable = (self.columns.iter().zip(&row.values))
            .filter(|((col, _), _)| col.nullable)
            .map(|(_, v)| matches!(v, Value::Null));
        let mut bits: Vec<bool> = self
            .fixed
            .then_some(true)
            .into_iter()
            .chain(nullable)
            .collect();
        if bits.is_empty() {
            return Vec::new();
        }
        if bits.len() % 8 == 0 {
            let last = bits.len() - 8;
            bits[last..].fill(true);
        }
        (bits.chunks(8))
            .map(|byte| {
                (0..8).fold(0, |b, at| {
                    b | u8::from(byte.get(at).copied().unwrap_or(true)) << at
                })
            })
            .collect()
    }
}

fn absent(col: &ColumnSchema) -> Option<Absent> {
    let mut out = Vec::new();
    let computed =
        col.runtime_default.is_some() || col.mysql.as_ref().is_some_and(|m| m.expr_default);
    match &col.default {
        Some(v) if !computed && !matches!(v, Value::Null) => field::value(col, v, &mut out)?,
        _ => field::zero(col, &mut out)?,
    }
    Some(out)
}
