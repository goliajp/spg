//! A NULL an UPDATE gives a NOT NULL column in a MySQL session, as MySQL
//! 9.7 answers it: strict mode refuses it, any other stores the type's
//! implicit value, not the column's DEFAULT, with warning 1048. A table
//! with BEFORE UPDATE triggers holds the NULL until they have run, since
//! one may repair it; a NULL a trigger leaves there itself is refused.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, DataType, Value};

use super::fk_row_triggers::TriggerList;
use super::row_warnings::RowWarnings;
use crate::{EngineError, MysqlWarning};

/// What the column stores for a NULL; `None` for a type MySQL has not.
pub(super) fn implicit_value(col: &ColumnSchema) -> Result<Option<Value<'static>>, EngineError> {
    let zero = match col.ty {
        // no calendar or precision applies to these
        DataType::Date => return Ok(Some(Value::ZeroDate)),
        DataType::Timestamp | DataType::Timestamptz => return Ok(Some(Value::ZeroTimestamp)),
        DataType::SmallInt | DataType::Int | DataType::BigInt | DataType::Numeric { .. } => {
            Value::BigInt(0)
        }
        DataType::Float | DataType::Real => Value::Float(0.0),
        DataType::Bool => Value::Bool(false),
        DataType::Text | DataType::Varchar(_) | DataType::Char(_) => Value::text(""),
        DataType::Bytes => {
            let fixed = col.mysql_binary.filter(|b| b.fixed);
            Value::bytes(alloc::vec![0u8; fixed.map_or(0, |b| b.len as usize)])
        }
        DataType::Bit(n) => {
            let bits = n.max(1);
            Value::bit_string(bits, alloc::vec![0u8; bits.div_ceil(8) as usize])
        }
        DataType::Time => Value::Time(0),
        DataType::Year => Value::Year(0),
        DataType::Json | DataType::Jsonb => Value::json("null"),
        _ => return Ok(None),
    };
    super::mysql_assign::stored(zero, col).map(Some)
}

/// Whether `v` is a NULL `col` does not take.
pub(super) fn breaks(v: &Value<'_>, col: &ColumnSchema) -> bool {
    v.is_null() && !col.nullable && col.generated_stored_expr.is_none()
}

/// What is made of such a NULL in `table`.
pub(crate) struct NullRule<'a> {
    pub(crate) table: &'a str,
    pub(crate) strict: bool,
}

impl NullRule<'_> {
    fn refuse(&self, col: &ColumnSchema, row: &[Value<'static>]) -> EngineError {
        crate::constraints::null_refused(&col.name, row, self.table)
    }

    /// What `col` stores for the NULL the statement gave it in `row`.
    pub(super) fn store(
        &self,
        col: &ColumnSchema,
        row: &[Value<'static>],
        warnings: &mut Vec<MysqlWarning>,
    ) -> Result<Value<'static>, EngineError> {
        let implicit = if self.strict {
            None
        } else {
            implicit_value(col)?
        };
        let Some(v) = implicit else {
            return Err(self.refuse(col, row));
        };
        warnings.push(MysqlWarning {
            level: "Warning",
            code: 1048,
            message: alloc::format!("Column '{}' cannot be null", col.name),
        });
        Ok(v)
    }
}

/// The NULLs a statement's SET left for the BEFORE triggers, settled row by row.
pub(crate) struct HeldNulls<'a> {
    pub(crate) rule: NullRule<'a>,
    pub(crate) warnings: &'a mut RowWarnings,
}

impl HeldNulls<'_> {
    /// The triggers of the row at `pos` are next.
    pub(crate) fn take_up(&mut self, pos: usize) {
        self.warnings.at = Some(pos);
    }

    /// The columns of `row` that hold a NULL of the statement's which no
    /// trigger of `list` assigns.
    pub(crate) fn of_statement(
        cols: &[ColumnSchema],
        row: &[Value<'static>],
        list: &TriggerList,
    ) -> Result<Vec<usize>, EngineError> {
        let mut held: Vec<usize> = (row.iter().zip(cols).enumerate())
            .filter(|(_, (v, c))| breaks(v, c))
            .map(|(i, _)| i)
            .collect();
        if held.is_empty() {
            return Ok(held);
        }
        for (fd, ..) in list {
            let set: Vec<String> = crate::mysql_triggers::assigned_columns(fd)?;
            held.retain(|&i| !set.iter().any(|n| n.eq_ignore_ascii_case(&cols[i].name)));
        }
        Ok(held)
    }

    /// The row at `pos` once its triggers have run; MySQL takes the
    /// columns in the table's order, not in SET's.
    pub(crate) fn settle(
        &mut self,
        pos: usize,
        cols: &[ColumnSchema],
        held: &[usize],
        row: &mut [Value<'static>],
    ) -> Result<(), EngineError> {
        for (i, col) in cols.iter().enumerate().take(row.len()) {
            if !breaks(&row[i], col) {
                continue;
            }
            if !held.contains(&i) {
                return Err(self.rule.refuse(col, row));
            }
            let mut one = Vec::new();
            row[i] = self.rule.store(col, row, &mut one)?;
            self.warnings.extend(pos, one);
        }
        Ok(())
    }
}
