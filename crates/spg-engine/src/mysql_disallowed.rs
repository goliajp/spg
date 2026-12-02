//! What MySQL 9.7 allows in no generated column, CHECK or index expression:
//! a call that answers otherwise from one statement to the next, a variable
//! and a subquery. PostgreSQL asks whether each call is IMMUTABLE, which
//! refuses `concat(x, 'q')`.

use alloc::format;
use alloc::string::{String, ToString};

use spg_sql::ast::Expr;
use spg_storage::{CheckConstraint, ColumnSchema};

use crate::EngineError;

enum Fault {
    Call(String),
    Variable,
    Subquery,
}

/// The name MySQL gives the call in its refusal, when it refuses it.
fn disallowed(name: &str) -> Option<&'static str> {
    Some(match name.to_ascii_lowercase().as_str() {
        "now" | "current_timestamp" | "localtime" | "localtimestamp" => "now",
        "curdate" | "current_date" => "curdate",
        "curtime" | "current_time" => "curtime",
        "database" | "schema" | "current_database" => "database",
        "user" | "session_user" | "system_user" => "user",
        "version" => "version()",
        "rand" => "rand",
        "uuid" => "uuid",
        "uuid_short" => "uuid_short",
        "connection_id" => "connection_id",
        "current_user" => "current_user",
        "current_role" => "current_role",
        "last_insert_id" => "last_insert_id",
        "sleep" => "sleep",
        "unix_timestamp" => "unix_timestamp",
        "utc_date" => "utc_date",
        "utc_time" => "utc_time",
        "utc_timestamp" => "utc_timestamp",
        "sysdate" => "sysdate",
        "row_count" => "row_count",
        "found_rows" => "found_rows",
        "get_lock" => "get_lock",
        "release_lock" => "release_lock",
        "release_all_locks" => "release_all_locks",
        "is_free_lock" => "is_free_lock",
        "is_used_lock" => "is_used_lock",
        "benchmark" => "benchmark",
        "load_file" => "load_file",
        _ => return None,
    })
}

fn fault(e: &Expr) -> Option<Fault> {
    let mut found = None;
    crate::describe::walk_expr(e, &mut |n| {
        let here = match n {
            Expr::FunctionCall { name, .. } if name.starts_with("__spg_") => {
                (name.ends_with("_var")).then_some(Fault::Variable)
            }
            Expr::FunctionCall { name, .. } => disallowed(name).map(|n| Fault::Call(n.to_string())),
            Expr::ScalarSubquery(_)
            | Expr::Exists { .. }
            | Expr::InSubquery { .. }
            | Expr::RowInSubquery { .. }
            | Expr::RowCmpSubquery { .. } => Some(Fault::Subquery),
            _ => None,
        };
        if found.is_none() {
            found = here;
        }
    });
    found
}

fn columns_read(e: &Expr, mut f: impl FnMut(&str)) {
    crate::describe::walk_expr(e, &mut |n| {
        if let Expr::Column(c) = n {
            f(&c.name);
        }
    });
}

/// The refusal of the generated `column`, one of `columns`, for `e`.
pub(crate) fn generated(
    e: &Expr,
    column: &ColumnSchema,
    columns: &[ColumnSchema],
) -> Option<EngineError> {
    let name = &column.name;
    if let Some(f) = fault(e) {
        return Some(EngineError::Unsupported(match f {
            Fault::Call(call) => format!(
                "Expression of generated column '{name}' contains a disallowed function: {call}."
            ),
            Fault::Subquery => {
                format!("Expression of generated column '{name}' contains a disallowed function.")
            }
            Fault::Variable => format!(
                "Default value expression of column '{name}' cannot refer user or system variables."
            ),
        }));
    }
    let place = |n: &str| columns.iter().position(|c| c.name.eq_ignore_ascii_case(n));
    let own = place(name);
    let mut refused = None;
    columns_read(e, |n| {
        let Some(at) = place(n).filter(|_| refused.is_none()) else {
            return;
        };
        if columns[at].generated_stored_expr.is_some() && Some(at) >= own {
            refused = Some(String::from(
                "Generated column can refer only to generated columns defined prior to it.",
            ));
        } else if columns[at].auto_increment {
            refused = Some(format!(
                "Generated column '{name}' cannot refer to auto-increment column."
            ));
        }
    });
    refused.map(EngineError::Unsupported)
}

/// The refusal of a CHECK.
pub(crate) fn check(c: &CheckConstraint) -> Option<EngineError> {
    let e = spg_sql::parser::parse_expression(&c.expr).ok()?;
    let head = "An expression of a check constraint";
    let name = c.name.as_deref().unwrap_or_default();
    Some(EngineError::Unsupported(match fault(&e)? {
        Fault::Call(call) => format!("{head} '{name}' contains disallowed function: {call}."),
        Fault::Subquery => format!("{head} '{name}' contains disallowed function."),
        Fault::Variable => format!("{head} '{name}' cannot refer to a user or system variable."),
    }))
}

/// The refusal of an index on `e`.
pub(crate) fn index(e: &Expr, name: &str) -> Result<(), EngineError> {
    fault(e).map_or(Ok(()), |_| {
        Err(EngineError::Unsupported(format!(
            "Expression of functional index '{name}' contains a disallowed function."
        )))
    })
}
