//! The statement EXECUTE runs.

use alloc::collections::BTreeMap;
use alloc::string::String;

use spg_sql::ast::{Expr, Statement};
use spg_sql::parser::{parse_older_statement_reading, parse_statement_reading};
use spg_storage::{Row, Value};

use super::cursor_stmt::{eval, refused};
use super::{BodyCtx, TriggerError, into};

/// The text an EXECUTE runs, read as a client's statement, or in an older
/// release's routine as that release read it.
pub(super) fn read(ctx: &BodyCtx<'_>, text: &str) -> Result<Statement, TriggerError> {
    let types = super::moved_path::dynamic_types(ctx.trace);
    let read = if crate::replay_mode::older_writer() {
        parse_older_statement_reading(text, &types).and_then(|(stmt, calls)| {
            if let Some(refuse) = ctx.trace.and_then(|t| t.two_positions) {
                refuse(&stmt, calls)?;
            }
            Ok(stmt)
        })
    } else {
        parse_statement_reading(text, &types)
    };
    read.map_err(|e| crate::plpgsql::errors::sql_error(ctx.function, &crate::EngineError::Parse(e)))
}

/// The statement an EXECUTE's text is, its USING values in place.
pub(super) fn statement(
    ctx: &BodyCtx<'_>,
    (new, old, locals): (
        Option<&Row<'static>>,
        Option<&Row<'static>>,
        &BTreeMap<String, Value<'static>>,
    ),
    sql: &Expr,
    using: &[Expr],
) -> Result<Statement, TriggerError> {
    let text = match eval(ctx, (new, old, locals), sql)? {
        Value::Null => {
            let msg = String::from("query string argument of EXECUTE is null");
            return Err(refused(ctx, "22004", msg));
        }
        Value::Text(t) => t.into_owned(),
        other => crate::eval::value_to_text(&other),
    };
    let mut query = read(ctx, &text)?;
    let values = into::using_values(ctx, (new, old, locals), using)?;
    into::bind_using(ctx, &mut query, &values)?;
    Ok(query)
}
