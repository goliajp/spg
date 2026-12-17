//! MySQL's all-zero date and time, which no PostgreSQL date or timestamp
//! can be: a PostgreSQL session that reads one is refused, 22008.

use alloc::format;
use alloc::string::String;

use spg_storage::{DataType, Row, Value};

use crate::eval::EvalError;
use crate::{ColumnSchema, Engine, EngineError};

/// The refusal of `zero` read from `column` as `ty`.
fn refusal(zero: &Value<'_>, column: Option<&str>, ty: DataType) -> EngineError {
    let (what, reads) = match zero {
        Value::ZeroDate => ("date '0000-00-00'", "date"),
        _ if ty == DataType::Timestamptz => {
            ("datetime '0000-00-00 00:00:00'", "timestamp with time zone")
        }
        _ => (
            "datetime '0000-00-00 00:00:00'",
            "timestamp without time zone",
        ),
    };
    let place = column.map_or_else(String::new, |c| format!(" in column \"{c}\""));
    EngineError::Eval(EvalError::Raised {
        sqlstate: "22008".into(),
        message: format!("MySQL zero {what}{place} cannot be represented as {reads}"),
    })
}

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
    match zero_in(v) {
        None => Ok(()),
        Some(zero) => Err(refusal(
            zero,
            column.map(|c| c.name.as_str()),
            column.map_or(DataType::Timestamp, |c| c.ty),
        )),
    }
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
