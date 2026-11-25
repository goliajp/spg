//! A Function Scan's estimate, as PostgreSQL 18.6 makes it: its rows a
//! hundredth apiece, the rows `generate_series` and `unnest` count from
//! arguments known when planning and `pg_proc.prorows` otherwise, and a
//! startup charge when an argument has to be evaluated.

use alloc::vec::Vec;

use spg_sql::ast::{Expr, Literal, SelectItem, SelectStatement, Statement, TableRef};
use spg_storage::{Row, Value};

use super::est_width;
use crate::Engine;

/// `(startup, total, rows, width)` for the function item `t`, called as `name`.
pub(super) fn of(engine: &Engine, t: &TableRef, name: &str) -> (f64, f64, u64, u64) {
    let cat = engine.active_catalog();
    let call = crate::table_fn_shape::function_item(t)
        .and_then(|(item, _)| crate::table_fn_shape::call(item))
        .filter(|(called, _)| called == name);
    let args: Vec<Expr> = call.map(|(_, a)| a).unwrap_or_default();
    let counted = match name {
        "generate_series" => series_rows(engine, &args),
        "unnest" => args.iter().map(array_len).max().flatten(),
        "json_table" | "xmltable" => Some(100),
        _ => None,
    };
    let listed = || {
        let srfs = crate::system_catalog::srf_procs::SRFS
            .iter()
            .filter(|s| s.name == name);
        let mut srfs = srfs.collect::<Vec<_>>();
        srfs.sort_by_key(|s| s.nargs != i32::try_from(args.len()).unwrap_or(-1));
        srfs.first().map(|s| s.rows as u64)
    };
    // an estimate is never below one row
    let rows = counted.or_else(listed).unwrap_or(1000).max(1);
    // a quarter-hundredth for each call or operator evaluating the arguments, a table
    // function's document and path among them
    let table_fn = if matches!(name, "json_table" | "xmltable") {
        2
    } else {
        0
    };
    let calls: usize = args.iter().map(calls).sum::<usize>() + table_fn;
    #[allow(clippy::cast_precision_loss)]
    let startup = calls as f64 * 0.0025;
    let typing = crate::describe_sample::Typing::Static;
    let cols = crate::describe::relation_columns(t, cat, typing, &[], 0).unwrap_or_default();
    #[allow(clippy::cast_precision_loss)]
    let total = rows as f64 * 0.01;
    (startup, startup + total, rows, est_width(&cols).max(1))
}

/// The calls and operators evaluating `e` costs, a constant's folded away.
fn calls(e: &Expr) -> usize {
    match e {
        Expr::FunctionCall { args, .. } => 1 + args.iter().map(calls).sum::<usize>(),
        Expr::Binary { lhs, rhs, .. } => 1 + calls(lhs) + calls(rhs),
        Expr::Cast { expr, .. } | Expr::Unary { expr, .. } => calls(expr),
        Expr::Array(items) => items.iter().map(calls).sum(),
        _ => 0,
    }
}

fn array_len(e: &Expr) -> Option<u64> {
    match e {
        Expr::Array(items) => u64::try_from(items.len()).ok(),
        Expr::Cast { expr, .. } => match expr.as_ref() {
            Expr::Literal(Literal::String(s)) => {
                let inner = s.trim().strip_prefix('{')?.strip_suffix('}')?;
                (!inner.contains(['{', '"'])).then(|| {
                    let n = inner.split(',').filter(|p| !p.trim().is_empty()).count();
                    u64::try_from(n).unwrap_or(0)
                })
            }
            _ => None,
        },
        _ => None,
    }
}

/// The rows `generate_series(start, stop[, step])` makes, its arguments
/// evaluated as planning evaluates the stable ones.
fn series_rows(engine: &Engine, args: &[Expr]) -> Option<u64> {
    let ctx = crate::eval::EvalContext::new(&[], None)
        .with_catalog(engine.active_catalog())
        .with_engine_session(engine);
    let row = Row { values: Vec::new() };
    // the clock read as the statement would read it, as planning evaluates a stable argument
    let items = args
        .iter()
        .cloned()
        .map(|expr| SelectItem::Expr { expr, alias: None });
    let select = SelectStatement {
        items: items.collect(),
        ..SelectStatement::default()
    };
    let mut stmt = Statement::Select(select);
    engine.fold_clock_calls(&mut stmt);
    let Statement::Select(folded) = stmt else {
        return None;
    };
    let value = |i: &SelectItem| match i {
        SelectItem::Expr { expr, .. } => crate::eval::eval_expr(expr, &row, &ctx).ok(),
        _ => None,
    };
    let vals: Vec<Value<'static>> = folded.items.iter().map(value).collect::<Option<_>>()?;
    let number = |v: &Value<'_>| match v {
        Value::Timestamp(us) => Some(*us as f64),
        Value::Interval {
            months: 0,
            days,
            micros,
            ..
        } => Some(f64::from(*days) * 86_400e6 + *micros as f64),
        Value::Null => None,
        v => crate::eval::value_to_text(v).parse::<f64>().ok(),
    };
    let start = number(vals.first()?)?;
    let stop = number(vals.get(1)?)?;
    let step = match vals.get(2) {
        Some(s) => number(s)?,
        None => 1.0,
    };
    if step == 0.0 {
        return None;
    }
    let n = ((stop - start) / step).floor() + 1.0;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Some(if n > 0.0 { n as u64 } else { 0 })
}
