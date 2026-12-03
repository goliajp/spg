//! What an event trigger's function can ask about the command that fired it:
//! `pg_event_trigger_ddl_commands`, `…_dropped_objects`, `…_table_rewrite_oid`
//! and `…_table_rewrite_reason`. A command run inside the function has its
//! own answers, and the outer ones come back when it is done.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, DataType, Row, Value};

use crate::eval::EvalError;
use crate::system_catalog::object_address::Catalogs;
use crate::{Engine, EngineError};

/// `(classid, objid, objsubid)`.
pub(super) type Address = (i64, i64, i32);

/// What a command did, as `pg_event_trigger_ddl_commands` lists it.
#[derive(Debug, Clone)]
pub(super) enum Done {
    Object {
        tag: &'static str,
        at: Address,
    },
    /// `GRANT` and its kin, which name a kind of object and none in particular.
    Privileges {
        tag: &'static str,
        kind: &'static str,
    },
}

/// One command that event triggers watch.
#[derive(Debug, Default, Clone)]
pub(crate) struct WatchedCommand {
    pub(super) done: Vec<Done>,
    /// The rows of `pg_event_trigger_dropped_objects`, while `sql_drop` fires.
    pub(super) dropped: Option<Vec<Row<'static>>>,
    /// The table and the reason, while `table_rewrite` fires.
    pub(super) rewrite: Option<(i64, i32)>,
}

const DDL_COMMANDS: &str = "pg_event_trigger_ddl_commands";
const DROPPED_OBJECTS: &str = "pg_event_trigger_dropped_objects";
const REWRITE_OID: &str = "pg_event_trigger_table_rewrite_oid";
const REWRITE_REASON: &str = "pg_event_trigger_table_rewrite_reason";

/// Whether `function` is one of the four.
pub(crate) fn asks(function: &str) -> bool {
    [DDL_COMMANDS, DROPPED_OBJECTS, REWRITE_OID, REWRITE_REASON]
        .iter()
        .any(|f| function.eq_ignore_ascii_case(f))
}

/// Whether `e` calls one of the four, which a context-free evaluator
/// cannot answer.
pub(crate) fn asked_in(e: &spg_sql::ast::Expr) -> bool {
    let mut found = false;
    crate::describe::walk_expr(e, &mut |n| {
        found |= matches!(n, spg_sql::ast::Expr::FunctionCall { name, .. } if asks(name));
    });
    found
}

/// The columns of the two that answer rows.
pub(crate) fn columns(function: &str) -> Option<Vec<ColumnSchema>> {
    use DataType::{Bool, Int, Oid, Text, TextArray};
    let cols: &[(&str, DataType)] = match function {
        DDL_COMMANDS => &[
            ("classid", Oid),
            ("objid", Oid),
            ("objsubid", Int),
            ("command_tag", Text),
            ("object_type", Text),
            ("schema_name", Text),
            ("object_identity", Text),
            ("in_extension", Bool),
            ("command", Text),
        ],
        DROPPED_OBJECTS => &[
            ("classid", Oid),
            ("objid", Oid),
            ("objsubid", Int),
            ("original", Bool),
            ("normal", Bool),
            ("is_temporary", Bool),
            ("object_type", Text),
            ("schema_name", Text),
            ("object_name", Text),
            ("object_identity", Text),
            ("address_names", TextArray),
            ("address_args", TextArray),
        ],
        _ => return None,
    };
    Some(
        cols.iter()
            .map(|(n, t)| ColumnSchema::new(*n, *t, true))
            .collect(),
    )
}

fn outside(function: &str) -> EvalError {
    let within = match function {
        DDL_COMMANDS => "an event trigger function",
        DROPPED_OBJECTS => "a sql_drop event trigger function",
        _ => "a table_rewrite event trigger function",
    };
    EvalError::Raised {
        sqlstate: Cow::Borrowed("39P03"),
        message: alloc::format!("{function}() can only be called in {within}"),
    }
}

/// The table being rewritten, or why; the two that answer rows are refused
/// here unless a query has their rows.
pub(crate) fn value(
    ctx: &crate::eval::EvalContext<'_>,
    function: &str,
) -> Result<Value<'static>, EvalError> {
    let rewrite = (ctx.table_rewrite).or_else(|| ctx.engine.and_then(Engine::table_rewrite));
    match (function, rewrite) {
        (REWRITE_OID, Some((oid, _))) => Ok(Value::BigInt(oid)),
        (REWRITE_REASON, Some((_, reason))) => Ok(Value::Int(reason)),
        _ => Err(outside(function)),
    }
}

impl Engine {
    /// The table the command being watched is about to rewrite, and why.
    pub(crate) fn table_rewrite(&self) -> Option<(i64, i32)> {
        self.sess().watched_commands.last()?.rewrite
    }

    /// The rows of `function`, when it is one of the two that answer rows.
    pub(crate) fn event_trigger_rows(
        &self,
        function: &str,
    ) -> Option<Result<Vec<Row<'static>>, EngineError>> {
        columns(function)?;
        let watched = self.sess().watched_commands.last();
        let rows = match function {
            DDL_COMMANDS => watched.map(|w| self.command_rows(&w.done)),
            _ => watched.and_then(|w| w.dropped.clone()),
        };
        Some(rows.ok_or_else(|| EngineError::Eval(outside(function))))
    }

    fn command_rows(&self, done: &[Done]) -> Vec<Row<'static>> {
        let from = Catalogs::default();
        done.iter()
            .filter_map(|d| self.command_row(&from, d))
            .collect()
    }

    /// `None` for an object the command, or a trigger since, dropped again.
    fn command_row(&self, from: &Catalogs, done: &Done) -> Option<Row<'static>> {
        let text = |s: Option<String>| s.map_or(Value::Null, Value::text);
        let (at, tag, kind, schema, identity) = match done {
            Done::Privileges { tag, kind } => (None, *tag, String::from(*kind), None, None),
            Done::Object { tag, at } => {
                let named = self.name_object_from(from, at.0, at.1, at.2)?;
                let schema = named.schema.map(shown_schema);
                (Some(*at), *tag, named.kind, schema, Some(named.identity))
            }
        };
        Some(Row::new(alloc::vec![
            at.map_or(Value::Null, |a| Value::BigInt(a.0)),
            at.map_or(Value::Null, |a| Value::BigInt(a.1)),
            at.map_or(Value::Null, |a| Value::Int(a.2)),
            Value::text(tag),
            Value::text(kind),
            text(schema),
            text(identity),
            Value::Bool(false),
            Value::Null,
        ]))
    }
}

/// A schema as these functions show it: every temporary one is `pg_temp`.
pub(super) fn shown_schema(schema: String) -> String {
    if schema.starts_with("pg_temp_") {
        String::from("pg_temp")
    } else {
        schema
    }
}
