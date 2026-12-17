//! A PostgreSQL session's rows hold no MySQL all-zero date: reading one is
//! refused, 22008.

use spg_storage::{DataType, Row, Value};

use crate::zero_dates::unrepresentable;
use crate::{ColumnSchema, Engine, EngineError};

/// The all-zero value `v` is, or holds in a record.
fn zero_in<'v, 'a>(v: &'v Value<'a>) -> Option<&'v Value<'a>> {
    match v {
        Value::ZeroDate | Value::ZeroTimestamp => Some(v),
        Value::Composite(fields) => fields.iter().find_map(|(_, f)| zero_in(f)),
        Value::RecordArray(items) => items.iter().find_map(zero_in),
        _ => None,
    }
}

/// Refuse `v`, a cell of `column`, where it is or holds an all-zero date.
///
/// # Errors
/// 22008, naming the column, the MySQL value and the PostgreSQL type.
pub fn check_cell(v: &Value<'_>, column: Option<&ColumnSchema>) -> Result<(), EngineError> {
    let refused = zero_in(v).and_then(|zero| {
        unrepresentable(zero, column.map(|c| c.ty), column.map(|c| c.name.as_str()))
    });
    refused.map_or(Ok(()), |e| Err(EngineError::Eval(e)))
}

impl Engine {
    /// A statement's rows as a PostgreSQL client reads them; a routine's
    /// own queries read what the table holds.
    pub(crate) fn refuse_zero_dates(
        &self,
        columns: &[ColumnSchema],
        rows: &[Row<'static>],
    ) -> Result<(), EngineError> {
        if self.sess().speaks_mysql || self.sess().routine_depth > 0 {
            return Ok(());
        }
        let never = |ty| {
            matches!(
                ty,
                DataType::SmallInt
                    | DataType::Int
                    | DataType::BigInt
                    | DataType::Float
                    | DataType::Bool
            )
        };
        for (i, c) in columns.iter().enumerate().filter(|(_, c)| !never(c.ty)) {
            for row in rows {
                if let Some(v) = row.values.get(i) {
                    check_cell(v, Some(c))?;
                }
            }
        }
        Ok(())
    }
}
