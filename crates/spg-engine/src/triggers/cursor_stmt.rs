//! PL/pgSQL's OPEN, FETCH, MOVE and CLOSE, and its FOR loop over a cursor:
//! each runs the cursor command of its name against the session's cursors,
//! so a cursor one function opens another, or the client, reads.

use alloc::borrow::Cow;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::plpgsql_cursor::{CursorDecl, CursorSource, CursorStep, CursorStmt};
use spg_sql::ast::{CursorDirection, Expr, PlPgSqlStmt, PlPgSqlStmtKind, Statement};
use spg_sql::cursor_option::CursorOption;
use spg_storage::{Row, Value};

use super::{BodyCtx, BodyOutcome, DeferredEmbeddedStmt, TriggerError};
use super::{eval_with_new_old_and_locals, execute_stmts, into, jump_is_mine};
use crate::plpgsql::{labels, records, set_local, types};

type Locals = BTreeMap<String, Value<'static>>;

/// NEW, OLD and the locals a statement runs with.
type At<'a> = (
    Option<&'a Row<'static>>,
    Option<&'a Row<'static>>,
    &'a mut Locals,
);

/// The word PostgreSQL's CONTEXT has for `c`.
pub(super) const fn kind_name(c: &CursorStmt) -> &'static str {
    match c {
        CursorStmt::Open { .. } => "OPEN",
        CursorStmt::Fetch { .. } => "FETCH",
        CursorStmt::Move { .. } => "MOVE",
        CursorStmt::Close { .. } => "CLOSE",
    }
}

fn refused(ctx: &BodyCtx<'_>, sqlstate: &'static str, message: String) -> TriggerError {
    if let Some(t) = ctx.trace {
        *t.text.borrow_mut() = None;
    }
    TriggerError::Sql {
        function: ctx.function.into(),
        sqlstate: Cow::Borrowed(sqlstate),
        message,
    }
}

fn eval(
    ctx: &BodyCtx<'_>,
    (new, old, locals): (Option<&Row<'static>>, Option<&Row<'static>>, &Locals),
    e: &Expr,
) -> Result<Value<'static>, TriggerError> {
    eval_with_new_old_and_locals(
        e,
        new,
        old,
        locals,
        ctx.columns,
        ctx.table_name,
        ctx.params,
        ctx.default_text_search_config,
        ctx.select_into_resolver,
    )
    .map_err(|c| ctx.failed(c))
}

/// Run a cursor command; the count it answers.
fn run(ctx: &BodyCtx<'_>, stmt: &Statement) -> Result<u64, TriggerError> {
    let (Some(write), Some(trace)) = (ctx.write_resolver, ctx.trace) else {
        return Err(TriggerError::UnsupportedConstruct {
            function: ctx.function.into(),
            detail: String::from("a cursor needs a statement that can open one"),
        });
    };
    write(stmt)?;
    Ok(trace.rows.get())
}

/// The portal the variable holds the name of, if it holds one.
fn portal(ctx: &BodyCtx<'_>, locals: &Locals, var: &str) -> Result<Option<String>, TriggerError> {
    let held = match var.strip_prefix('$').and_then(|n| n.parse::<usize>().ok()) {
        Some(n) => ctx.params.get(n.wrapping_sub(1)),
        None => locals
            .get(&var.to_ascii_lowercase())
            .or_else(|| locals.get(var)),
    };
    match held {
        Some(Value::Text(name)) => Ok(Some(String::from(&**name))),
        Some(Value::Null) => Ok(None),
        _ => Err(refused(
            ctx,
            "42601",
            format!("\"{var}\" is not a known variable"),
        )),
    }
}

fn open_portal(ctx: &BodyCtx<'_>, locals: &Locals, var: &str) -> Result<String, TriggerError> {
    portal(ctx, locals, var)?
        .ok_or_else(|| refused(ctx, "22004", format!("cursor variable \"{var}\" is null")))
}

/// Open `query` under the name `var` holds, or one made for it, which
/// `var` then holds.
fn declare(
    ctx: &BodyCtx<'_>,
    locals: &mut Locals,
    var: &str,
    scroll: Option<bool>,
    query: Statement,
) -> Result<(), TriggerError> {
    let held = portal(ctx, locals, var)?;
    let options = match scroll {
        Some(true) => alloc::vec![CursorOption::Scroll],
        Some(false) => alloc::vec![CursorOption::NoScroll],
        None => Vec::new(),
    };
    let stmt = Statement::DeclareCursor {
        name: held.clone().unwrap_or_default(),
        options,
        hold: false,
        source: format!("{query}"),
        query: alloc::boxed::Box::new(query),
    };
    let numbered = run(ctx, &stmt)?;
    if held.is_none() {
        let name = crate::cursor::unnamed_portal(numbered);
        set_local(locals, var, Value::text(name)).map_err(|c| ctx.failed(c))?;
    }
    Ok(())
}

/// A bound cursor's query with its arguments in place.
fn bound_query(
    ctx: &BodyCtx<'_>,
    (new, old, locals): (Option<&Row<'static>>, Option<&Row<'static>>, &Locals),
    var: &str,
    decl: &CursorDecl,
    args: &[Expr],
) -> Result<Statement, TriggerError> {
    let mut scope = locals.clone();
    for ((name, ty), arg) in decl.params.iter().zip(args) {
        let v = eval(ctx, (new, old, locals), arg)?;
        let v = types::coerce(ty, v).map_err(|c| ctx.failed(c))?;
        scope.insert(format!("{var}.{name}"), v.clone());
        scope.insert(name.to_ascii_lowercase(), v);
    }
    let mut query = Statement::Select(decl.query.clone());
    super::substitute_trigger_context_in_statement(&mut query, new, old, &scope, ctx.columns)
        .map_err(|c| ctx.failed(c))?;
    Ok(query)
}

fn open(
    ctx: &BodyCtx<'_>,
    (new, old, locals): At<'_>,
    var: &str,
    source: &CursorSource,
) -> Result<(), TriggerError> {
    let (scroll, query) = match source {
        CursorSource::Bound { decl, args } => (
            decl.scroll,
            bound_query(ctx, (new, old, locals), var, decl, args)?,
        ),
        CursorSource::Query { scroll, query } => {
            let mut query = query.clone();
            super::substitute_trigger_context_in_statement(
                &mut query,
                new,
                old,
                locals,
                ctx.columns,
            )
            .map_err(|c| ctx.failed(c))?;
            (*scroll, query)
        }
        CursorSource::Execute { scroll, sql, using } => {
            let text = match eval(ctx, (new, old, locals), sql)? {
                Value::Null => {
                    let msg = String::from("query string argument of EXECUTE is null");
                    return Err(refused(ctx, "22004", msg));
                }
                Value::Text(t) => t.into_owned(),
                other => crate::eval::value_to_text(&other),
            };
            let mut query = spg_sql::parser::parse_statement(&text).map_err(|e| {
                crate::plpgsql::errors::sql_error(ctx.function, &crate::EngineError::Parse(e))
            })?;
            let values = into::using_values(ctx, (new, old, locals), using)?;
            into::bind_using(ctx, &mut query, &values)?;
            (*scroll, query)
        }
    };
    declare(ctx, locals, var, scroll, query)
}

fn direction(
    ctx: &BodyCtx<'_>,
    at: (Option<&Row<'static>>, Option<&Row<'static>>, &Locals),
    step: &CursorStep,
) -> Result<CursorDirection, TriggerError> {
    let (count, of): (&Expr, fn(i64) -> CursorDirection) = match step {
        CursorStep::Fixed(d) => return Ok(*d),
        CursorStep::Absolute(e) => (e, CursorDirection::Absolute),
        CursorStep::Relative(e) => (e, CursorDirection::Relative),
        CursorStep::Forward(e) => (e, CursorDirection::Count),
        CursorStep::Backward(e) => (e, CursorDirection::Backward),
    };
    let n = match types::coerce("bigint", eval(ctx, at, count)?).map_err(|c| ctx.failed(c))? {
        Value::BigInt(n) => n,
        _ => {
            let msg = String::from("relative or absolute cursor position is null");
            return Err(refused(ctx, "22004", msg));
        }
    };
    Ok(of(n))
}

pub(super) fn execute(
    ctx: &BodyCtx<'_>,
    (new, old, locals): At<'_>,
    stmt: &CursorStmt,
) -> Result<(), TriggerError> {
    match stmt {
        CursorStmt::Open { cursor, source } => open(ctx, (new, old, locals), cursor, source),
        CursorStmt::Fetch { cursor, step, into } => {
            let name = open_portal(ctx, locals, cursor)?;
            let direction = direction(ctx, (new, old, locals), step)?;
            let fetch = Statement::FetchCursor { name, direction };
            let (cols, rows) = into::rows_of(ctx, &fetch)?;
            moved(ctx, locals, rows.len() as u64);
            into::bind(ctx, locals, (into, false, into::From::Select), &cols, rows)
        }
        CursorStmt::Move { cursor, step } => {
            let name = open_portal(ctx, locals, cursor)?;
            let direction = direction(ctx, (new, old, locals), step)?;
            let n = run(ctx, &Statement::MoveCursor { name, direction })?;
            moved(ctx, locals, n);
            Ok(())
        }
        CursorStmt::Close { cursor } => {
            let name = Some(open_portal(ctx, locals, cursor)?);
            run(ctx, &Statement::CloseCursor { name }).map(|_| ())
        }
    }
}

/// FOUND and ROW_COUNT after a motion over `n` rows.
fn moved(ctx: &BodyCtx<'_>, locals: &mut Locals, n: u64) {
    ctx.rows.set(n);
    super::diagnostics::set_found(locals, n > 0);
}

/// What `FOR var IN cursor [(args)] LOOP` runs over.
struct ForCursor<'a> {
    var: &'a str,
    cursor: &'a str,
    decl: &'a CursorDecl,
    args: &'a [Expr],
    body: &'a [PlPgSqlStmt],
    label: Option<&'a str>,
}

/// The cursor is opened, read to its end and closed; a variable that held
/// no name holds none again.
pub(super) fn for_cursor(
    stmt: &PlPgSqlStmtKind,
    (current_new, old, locals, ctx): (
        &mut Option<Row<'static>>,
        Option<&Row<'static>>,
        &mut Locals,
        &BodyCtx<'_>,
    ),
    deferred: &mut Vec<DeferredEmbeddedStmt>,
) -> Result<BodyOutcome, TriggerError> {
    let PlPgSqlStmtKind::ForCursor {
        var,
        cursor,
        decl,
        args,
        body,
        label,
    } = stmt
    else {
        return Ok(BodyOutcome::FellThrough);
    };
    let each = &ForCursor {
        var,
        cursor,
        decl,
        args,
        body,
        label: label.as_deref(),
    };
    let held = portal(ctx, locals, each.cursor)?;
    let at = (current_new.as_ref(), old, &*locals);
    let query = bound_query(ctx, at, each.cursor, each.decl, each.args)?;
    declare(ctx, locals, each.cursor, each.decl.scroll, query)?;
    let name = open_portal(ctx, locals, each.cursor)?;
    let scope = labels::enter(locals, each.label, &[each.var.into()], false);
    let walked = walk(each, &name, (current_new, old, &mut *locals, ctx), deferred);
    labels::leave(locals, scope);
    let outcome = walked?;
    run(ctx, &Statement::CloseCursor { name: Some(name) })?;
    if held.is_none() {
        set_local(locals, each.cursor, Value::Null).map_err(|c| ctx.failed(c))?;
    }
    Ok(outcome)
}

fn walk(
    each: &ForCursor<'_>,
    name: &str,
    (current_new, old, locals, ctx): (
        &mut Option<Row<'static>>,
        Option<&Row<'static>>,
        &mut Locals,
        &BodyCtx<'_>,
    ),
    deferred: &mut Vec<DeferredEmbeddedStmt>,
) -> Result<BodyOutcome, TriggerError> {
    let fetch = Statement::FetchCursor {
        name: name.into(),
        direction: CursorDirection::Next,
    };
    let mut any = false;
    loop {
        let (cols, rows) = into::rows_of(ctx, &fetch)?;
        let Some(row) = rows.into_iter().next() else {
            break;
        };
        any = true;
        records::bind_row(locals, each.var, &cols, row).map_err(|c| ctx.failed(c))?;
        match execute_stmts(each.body, current_new, old, locals, ctx, deferred)? {
            BodyOutcome::FellThrough => {}
            BodyOutcome::Continue(t) if jump_is_mine(each.label, t.as_deref()) => {}
            BodyOutcome::Break(t) if jump_is_mine(each.label, t.as_deref()) => break,
            early => return Ok(early),
        }
    }
    super::diagnostics::set_found(locals, any);
    Ok(BodyOutcome::FellThrough)
}
