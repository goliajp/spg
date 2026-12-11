//! The statements a client named with the protocol's Parse. PostgreSQL 18.6
//! keeps them in the same namespace as SQL `PREPARE`: either kind's name
//! refuses the other (42P05), `DEALLOCATE` drops a Parse-named statement and
//! Close drops a SQL-prepared one, and `pg_prepared_statements` lists both,
//! told apart by `from_sql`.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Statement;
use spg_storage::{ColumnSchema, Row, Value};

use crate::{Engine, EngineError};

/// What `pg_prepared_statements` shows of one Parse-named statement.
#[derive(Debug, Clone)]
pub(crate) struct WireStatement {
    /// The query text exactly as Parse carried it.
    pub(crate) text: String,
    pub(crate) prepared_at: Option<i64>,
    pub(crate) param_types: Vec<(i64, String)>,
    pub(crate) result_types: Option<Vec<(i64, String)>>,
}

/// The session's Parse-named statements, and the names `DEALLOCATE` or
/// `DISCARD ALL` dropped that the connection has not yet forgotten.
#[derive(Debug, Clone, Default)]
pub(crate) struct WireNames {
    pub(crate) statements: BTreeMap<String, WireStatement>,
    dropped: Vec<String>,
}

impl WireNames {
    pub(crate) fn drop_all(&mut self) {
        let names = core::mem::take(&mut self.statements).into_keys();
        self.dropped.extend(names);
    }

    pub(crate) fn drop_one(&mut self, name: &str) -> bool {
        let found = self.statements.remove(name).is_some();
        if found {
            self.dropped.push(String::from(name));
        }
        found
    }
}

pub(crate) fn already_exists(name: &str) -> EngineError {
    EngineError::Unsupported(alloc::format!(
        "prepared statement \"{name}\" already exists"
    ))
}

impl Engine {
    /// Record the statement Parse named `name` (the unnamed one is not
    /// recorded); a name either kind holds already is an error.
    pub fn name_wire_statement(
        &mut self,
        name: &str,
        text: &str,
        ast: &Statement,
        param_oids: &[u32],
        columns: &[ColumnSchema],
    ) -> Result<(), EngineError> {
        if name.is_empty() {
            return Ok(());
        }
        let sess = self.sess();
        if sess.prepared_statements.contains_key(name) || sess.wire.statements.contains_key(name) {
            return Err(already_exists(name));
        }
        let param_types = (param_oids.iter())
            .map(|&oid| {
                let oid = i64::from(oid);
                let name = crate::conversions::regtype_oid_to_name_owned(oid);
                (oid, name.unwrap_or_else(|| alloc::format!("{oid}")))
            })
            .collect();
        let statement = WireStatement {
            text: String::from(text),
            prepared_at: self.clock.map(|f| f()),
            param_types,
            result_types: super::result_types(ast, columns, &[]),
        };
        (self.sess_mut().wire.statements).insert(String::from(name), statement);
        Ok(())
    }

    /// The protocol's Close of statement `name`: drops it whichever way it
    /// was prepared; a name nothing holds is no error.
    pub fn close_statement(&mut self, name: &str) {
        self.sess_mut().wire.statements.remove(name);
        if self.sess().prepared_statements.contains_key(name) {
            alloc::sync::Arc::make_mut(&mut self.sess_mut().prepared_statements).remove(name);
        }
    }

    /// The Parse-named statements `DEALLOCATE` or `DISCARD ALL` dropped since the last call,
    /// which the connection forgets in turn.
    pub fn take_dropped_statements(&mut self) -> Vec<String> {
        if self.sess().wire.dropped.is_empty() {
            return Vec::new();
        }
        core::mem::take(&mut self.sess_mut().wire.dropped)
    }
}

/// One `pg_prepared_statements` row for a Parse-named statement. The plan
/// counts are not kept for these.
pub(crate) fn row((name, s): (&String, &WireStatement)) -> Row<'static> {
    let types = |list: &[(i64, String)]| {
        let named = list
            .iter()
            .map(|(o, n)| Some((*o, n.clone().into_boxed_str())));
        Value::RegArray(spg_storage::RegElem::Type, named.collect())
    };
    Row::new(alloc::vec![
        Value::text(name.clone()),
        Value::text(s.text.clone()),
        s.prepared_at.map_or(Value::Null, Value::Timestamp),
        types(&s.param_types),
        s.result_types.as_deref().map_or(Value::Null, types),
        Value::Bool(false),
        Value::BigInt(0),
        Value::BigInt(0),
    ])
}
