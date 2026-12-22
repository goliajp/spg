//! The rows a statement's INTO binds: `SELECT … INTO`, a DML statement's
//! `RETURNING … INTO`, and `EXECUTE … INTO`, each with or without STRICT,
//! as PostgreSQL 18.6 binds them.

use alloc::borrow::Cow;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem, SelectStatement, Statement};
use spg_storage::{Row, Value};

use super::{BodyCtx, TriggerError, eval_with_new_old_and_locals};
use crate::plpgsql::{records, set_local};

/// Which statement the INTO is on: a DML statement refuses more than one
/// row even without STRICT, and EXECUTE's refusal carries no HINT.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum From {
    Select,
    Dml,
    Execute,
}

/// The row a statement in `ctx`'s body is at, and its locals.
pub(super) type At<'r, 'l> = (
    Option<&'r Row<'static>>,
    Option<&'r Row<'static>>,
    &'l mut BTreeMap<String, Value<'static>>,
);

/// An error the INTO raises itself, with no line quoting the statement.
fn refused(ctx: &BodyCtx<'_>, sqlstate: &'static str, message: &str) -> TriggerError {
    if let Some(t) = ctx.trace {
        *t.text.borrow_mut() = None;
    }
    TriggerError::Sql {
        function: ctx.function.into(),
        sqlstate: Cow::Borrowed(sqlstate),
        message: message.into(),
    }
}

/// `var` (`x, y` binds each in turn) takes the first of `rows`; with
/// none, NULL. STRICT wants exactly one row, and a DML statement at most
/// one.
pub(super) fn bind(
    ctx: &BodyCtx<'_>,
    locals: &mut BTreeMap<String, Value<'static>>,
    (var, strict, from): (&str, bool, From),
    cols: &[String],
    rows: Vec<Vec<Value<'static>>>,
) -> Result<(), TriggerError> {
    if rows.len() > 1 && (strict || from == From::Dml) {
        let hint = if from == From::Execute {
            ""
        } else {
            "\nHINT:  Make sure the query returns a single row, or use LIMIT 1."
        };
        let message = alloc::format!("query returned more than one row{hint}");
        return Err(refused(ctx, "P0003", &message));
    }
    if rows.is_empty() && strict {
        return Err(refused(ctx, "P0002", "query returned no rows"));
    }
    let row = rows.into_iter().next().unwrap_or_default();
    bind_row(ctx, locals, var, cols, row)
}

/// One row bound to `var`, or to each of `x, y` in turn.
pub(super) fn bind_row(
    ctx: &BodyCtx<'_>,
    locals: &mut BTreeMap<String, Value<'static>>,
    var: &str,
    cols: &[String],
    row: Vec<Value<'static>>,
) -> Result<(), TriggerError> {
    if !var.contains(',') {
        return records::bind_row(locals, var, cols, row).map_err(|c| ctx.failed(c));
    }
    let mut cells = row.into_iter();
    for target in var.split(',') {
        let v = cells.next().unwrap_or(Value::Null);
        set_local(locals, target.trim(), v).map_err(|c| ctx.failed(c))?;
    }
    Ok(())
}

/// The rows `stmt` gives, run through the body's query callback.
pub(super) fn rows_of(
    ctx: &BodyCtx<'_>,
    stmt: &Statement,
) -> Result<(Vec<String>, Vec<Vec<Value<'static>>>), TriggerError> {
    let run = ctx
        .for_query_resolver
        .ok_or_else(|| TriggerError::UnsupportedConstruct {
            function: ctx.function.into(),
            detail: String::from("INTO: this body cannot run queries"),
        })?;
    run(stmt)
}

/// `SELECT … INTO [STRICT] var`: FOUND says whether a row was bound.
pub(super) fn select_into(
    ctx: &BodyCtx<'_>,
    (new_row, old_row, locals): At<'_, '_>,
    (var, body, strict): (&str, &SelectStatement, bool),
) -> Result<(), TriggerError> {
    let mut stmt = Statement::Select(body.clone());
    super::substitute_trigger_context_in_statement(
        &mut stmt,
        new_row,
        old_row,
        locals,
        ctx.columns,
    )
    .map_err(|c| ctx.failed(c))?;
    let (cols, rows) = rows_of(ctx, &stmt)?;
    let found = !rows.is_empty();
    ctx.rows.set(u64::from(found));
    bind(ctx, locals, (var, strict, From::Select), &cols, rows)?;
    locals.insert("found".into(), Value::Bool(found));
    Ok(())
}

/// `INSERT / UPDATE / DELETE … RETURNING … INTO [STRICT] var`: the
/// statement runs, and FOUND and ROW_COUNT say how many rows it wrote.
pub(super) fn dml_into(
    ctx: &BodyCtx<'_>,
    (new_row, old_row, locals): At<'_, '_>,
    (var, stmt, strict): (&str, &Statement, bool),
) -> Result<(), TriggerError> {
    let mut stmt = stmt.clone();
    super::substitute_trigger_context_in_statement(
        &mut stmt,
        new_row,
        old_row,
        locals,
        ctx.columns,
    )
    .map_err(|c| ctx.failed(c))?;
    let (cols, rows) = rows_of(ctx, &stmt)?;
    ctx.rows.set(rows.len() as u64);
    let found = !rows.is_empty();
    let from = if var == crate::writing_calls::sql_bodies::RESULT {
        From::Select
    } else {
        From::Dml
    };
    bind(ctx, locals, (var, strict, from), &cols, rows)?;
    locals.insert("found".into(), Value::Bool(found));
    Ok(())
}

/// The values of an EXECUTE's USING list.
pub(super) fn using_values(
    ctx: &BodyCtx<'_>,
    (new_row, old_row, locals): (
        Option<&Row<'static>>,
        Option<&Row<'static>>,
        &BTreeMap<String, Value<'static>>,
    ),
    using: &[Expr],
) -> Result<Vec<Value<'static>>, TriggerError> {
    using
        .iter()
        .map(|e| {
            eval_with_new_old_and_locals(
                e,
                new_row,
                old_row,
                locals,
                ctx.columns,
                ctx.table_name,
                ctx.params,
                ctx.default_text_search_config,
                ctx.select_into_resolver,
            )
            .map_err(|c| ctx.failed(c))
        })
        .collect()
}

/// `EXECUTE … INTO [STRICT] var`: ROW_COUNT is every row the statement
/// gave; FOUND is left as it was.
pub(super) fn execute_into(
    ctx: &BodyCtx<'_>,
    locals: &mut BTreeMap<String, Value<'static>>,
    (var, stmt, strict): (&str, &Statement, bool),
) -> Result<(), TriggerError> {
    let (cols, rows) = rows_of(ctx, stmt)?;
    ctx.rows.set(rows.len() as u64);
    bind(ctx, locals, (var, strict, From::Execute), &cols, rows)
}

/// `stmt` with each `$n` bound to the n-th USING value, as of that value's
/// type: a string or NULL is text, not a literal of unknown type.
pub(super) fn bind_using(
    ctx: &BodyCtx<'_>,
    stmt: &mut Statement,
    values: &[Value<'static>],
) -> Result<(), TriggerError> {
    let types: Vec<(String, String)> = values
        .iter()
        .map(|v| match v {
            Value::Null => String::from("text"),
            v => crate::conversions::pg_type_name_for_error_opt(v.data_type()),
        })
        .map(|t| (String::new(), t))
        .collect();
    let typed = types.iter().all(|(_, t)| t != "unknown");
    let bound = if typed {
        crate::substitute::substitute_arguments(stmt, values, &types)
    } else {
        crate::substitute::substitute_placeholders(stmt, values)
    };
    bound.map_err(|e| match e {
        // raised parsing the statement, so it carries the statement as QUERY
        crate::EngineError::Eval(crate::eval::EvalError::PlaceholderOutOfRange { n, .. }) => {
            TriggerError::Sql {
                function: ctx.function.into(),
                sqlstate: Cow::Borrowed("42P02"),
                message: alloc::format!("there is no parameter ${n}"),
            }
        }
        e => crate::plpgsql::errors::sql_error(ctx.function, &e),
    })
}

/// The expressions a write's RETURNING list holds.
pub(super) fn returning_exprs(stmt: &mut Statement) -> impl Iterator<Item = &mut Expr> {
    let returning = match stmt {
        Statement::Insert(s) => s.returning.as_mut(),
        Statement::Update(s) => s.returning.as_mut(),
        Statement::Delete(s) => s.returning.as_mut(),
        _ => None,
    };
    (returning.into_iter().flatten()).filter_map(|item| match item {
        spg_sql::ast::SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    })
}

/// `walk` over `stmt`, without the list it returns for a log a release
/// before 9.2.0 wrote: its `old.a` there named the row the write changed.
pub(super) fn beside_returning<R>(
    stmt: &mut Statement,
    walk: impl FnOnce(&mut Statement) -> R,
) -> R {
    fn list(stmt: &mut Statement) -> Option<&mut Option<Vec<SelectItem>>> {
        match stmt {
            Statement::Insert(s) => Some(&mut s.returning),
            Statement::Update(s) => Some(&mut s.returning),
            Statement::Delete(s) => Some(&mut s.returning),
            _ => None,
        }
    }
    if !crate::replay_mode::older_release() {
        return walk(stmt);
    }
    let held = list(stmt).and_then(Option::take);
    let walked = walk(stmt);
    if let Some(items) = list(stmt) {
        *items = held;
    }
    walked
}
