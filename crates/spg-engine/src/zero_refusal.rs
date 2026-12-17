//! A PostgreSQL client's rows hold no MySQL all-zero date, whatever dialect
//! its session is set to: reading one is refused, 22008.

use spg_storage::{DataType, Row, Value};

use crate::zero_dates::{unrepresentable, zero_in};
use crate::{ColumnSchema, Engine, EngineError};

/// Who a session's rows go to.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Reader {
    /// A client of the PostgreSQL protocol, also after `SET sql_mode`.
    pub(crate) postgresql: bool,
    /// No one yet: a cursor keeps the rows of the statement that runs.
    pub(crate) later: bool,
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

/// Whether column `i` of `rows`, of `c`'s type, can hold an all-zero date:
/// a date's, or a record's, which is typed text, text[] or jsonb and told by
/// its first value. A MySQL expression's text column may mix its values.
fn holds_zero(c: &ColumnSchema, i: usize, rows: &[Row<'static>], mysql: bool) -> bool {
    match c.ty {
        DataType::Date | DataType::Timestamp | DataType::Timestamptz => true,
        DataType::SmallInt
        | DataType::Int
        | DataType::BigInt
        | DataType::Float
        | DataType::Bool => false,
        _ => {
            let mut values = rows.iter().filter_map(|r| r.values.get(i));
            let first = values.find(|v| !matches!(v, Value::Null));
            mysql || matches!(first, Some(Value::Composite(_) | Value::RecordArray(_)))
        }
    }
}

impl Engine {
    /// The current session answers a client of the PostgreSQL protocol.
    pub fn set_postgresql_client(&mut self) {
        self.sess_mut().reader.postgresql = true;
    }

    /// A statement's rows as a PostgreSQL client reads them; a routine's
    /// own queries and a cursor's read what the table holds.
    pub(crate) fn refuse_zero_dates(
        &self,
        columns: &[ColumnSchema],
        rows: &[Row<'static>],
    ) -> Result<(), EngineError> {
        let s = self.sess();
        if s.speaks_mysql && !s.reader.postgresql || s.reader.later || s.routine_depth > 0 {
            return Ok(());
        }
        for (i, c) in columns.iter().enumerate() {
            if !holds_zero(c, i, rows, s.speaks_mysql) {
                continue;
            }
            for v in rows.iter().filter_map(|r| r.values.get(i)) {
                // the values of an ordinary row, told without a call
                if !matches!(v, Value::Null | Value::Date(_) | Value::Timestamp(_)) {
                    check_cell(v, Some(c))?;
                }
            }
        }
        Ok(())
    }
}
