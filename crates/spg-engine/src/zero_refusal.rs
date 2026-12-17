//! A PostgreSQL client's rows hold no MySQL all-zero date, whatever dialect
//! its session is set to: reading one is refused, 22008.

use spg_storage::{Row, Value};

use crate::zero_dates::{refuse_unless, unrepresentable, zero_in};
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

/// Refuse a record among `values`, about to be stored, that holds an
/// all-zero date where the session's client reads none: a record is stored as
/// JSON or text, which no later read tells from any other.
///
/// # Errors
/// 22008, naming the zero value.
pub(crate) fn refuse_stored_records(values: &[Value<'_>]) -> Result<(), EngineError> {
    for v in values {
        if matches!(v, Value::Composite(_) | Value::RecordArray(_)) {
            let mysql = crate::mysql_div_zero::active();
            refuse_unless(mysql, core::slice::from_ref(v)).map_err(EngineError::Eval)?;
        }
    }
    Ok(())
}

/// `v` as the text an assignment stores, refused as
/// [`refuse_stored_records`] refuses a record, a bare zero date included.
///
/// # Errors
/// 22008, naming the zero value.
pub(crate) fn as_text(v: &Value<'_>) -> Result<Value<'static>, EngineError> {
    let mysql = crate::mysql_div_zero::active();
    refuse_unless(mysql, core::slice::from_ref(v)).map_err(EngineError::Eval)?;
    Ok(Value::text(crate::eval::value_to_text(v)))
}

impl Engine {
    /// The current session answers a client of the PostgreSQL protocol.
    pub fn set_postgresql_client(&mut self) {
        self.sess_settings_mut().reader.postgresql = true;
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
        // every value: an expression's column mixes records, dates and text
        // whatever its type says, and an ordinary one is told without a call
        for row in rows {
            for (v, c) in row.values.iter().zip(columns) {
                if matches!(
                    v,
                    Value::Composite(_)
                        | Value::RecordArray(_)
                        | Value::ZeroDate
                        | Value::ZeroTimestamp
                ) {
                    check_cell(v, Some(c))?;
                }
            }
        }
        Ok(())
    }
}
