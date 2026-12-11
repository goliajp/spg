//! The statement EXECUTE runs.

use alloc::collections::BTreeMap;
use alloc::string::String;

use spg_sql::ast::{Expr, Statement};
use spg_storage::{Row, Value};

use super::cursor_stmt::{eval, refused};
use super::{BodyCtx, TriggerError, into};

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
    let types = super::moved_path::dynamic_types(ctx.trace);
    let query = spg_sql::parser::parse_statement_reading(&text, &types);
    let mut query = query.map_err(|e| {
        crate::plpgsql::errors::sql_error(ctx.function, &crate::EngineError::Parse(e))
    })?;
    let values = into::using_values(ctx, (new, old, locals), using)?;
    into::bind_using(ctx, &mut query, &values)?;
    Ok(query)
}
