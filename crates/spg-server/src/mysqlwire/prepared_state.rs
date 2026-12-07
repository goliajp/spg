use std::collections::HashMap;

use spg_engine::MysqlRowParam;
use spg_storage::{ColumnSchema, Value};

/// v7.17.0 Phase 3.P0-74 — per-session prepared-statement state. `stmt_id` is server-assigned,
/// 1-based; we never recycle slots within one session so a stale id from a long-running connector
/// never lands on a fresh statement.
#[derive(Default)]
pub(super) struct PreparedState {
    pub(super) next_id: u32,
    pub(super) by_id: HashMap<u32, PreparedEntry>,
}

pub(super) struct PreparedEntry {
    /// r1067 — the (type, flags) byte pairs from the last EXECUTE with
    /// new_params_bound_flag=1. MySQL clients (sysbench, connectors)
    /// send types once and set the flag to 0 on every later EXECUTE.
    pub(super) last_param_types: Vec<(u8, u8)>,
    pub(super) numeric_row_params: Vec<NumericRowParam>,
    pub(super) sql: String,
    /// Output column schemas captured at PREPARE so EXECUTE
    /// returns the same column shape without re-describing.
    pub(super) columns: Vec<ColumnSchema>,
    /// Number of `$N` / `?` placeholders the SQL declares.
    pub(super) param_count: u16,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum NumericRowParam {
    #[default]
    Unset,
    Integer,
    OtherNumber,
}

impl NumericRowParam {
    fn note_type(&mut self, wire_type: u8) {
        *self = match (*self, wire_type) {
            (Self::OtherNumber, _) | (_, 0x00 | 0x04 | 0x05 | 0x0d | 0xf6) => Self::OtherNumber,
            (_, 0x01..=0x03 | 0x08 | 0x09) => Self::Integer,
            _ => *self,
        };
    }
}

impl PreparedEntry {
    pub(super) fn row_params<'a>(
        &mut self,
        params: &'a [Value<'static>],
    ) -> Vec<MysqlRowParam<'a>> {
        params
            .iter()
            .zip(&self.last_param_types)
            .zip(&mut self.numeric_row_params)
            .map(|((value, &(ty, _)), numeric)| {
                if !value.is_null() {
                    numeric.note_type(ty);
                }
                match (ty, value) {
                    (_, Value::Null) if *numeric != NumericRowParam::Unset => {
                        MysqlRowParam::NullAfterNumber
                    }
                    // approximate bindings can warn for the parameter on every row read
                    (0x0f | 0xfd | 0xfe, Value::Text(text))
                        if *numeric == NumericRowParam::Integer =>
                    {
                        MysqlRowParam::TextAfterNumber(text)
                    }
                    (0x00 | 0xf6, Value::Text(text)) => MysqlRowParam::Decimal(text),
                    _ => MysqlRowParam::Value(value),
                }
            })
            .collect()
    }

    pub(super) fn clone_for_exec(&self) -> Self {
        Self {
            last_param_types: self.last_param_types.clone(),
            numeric_row_params: self.numeric_row_params.clone(),
            sql: self.sql.clone(),
            columns: self.columns.clone(),
            param_count: self.param_count,
        }
    }
}
