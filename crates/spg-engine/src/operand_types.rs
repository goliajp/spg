//! Refusals PostgreSQL 18.6 makes from the declared types of an expression's
//! operands before any row is read (a `COLLATE` on a type that takes none,
//! `"char" || text`, a call no form takes), where SPG answered over no rows.
//! A release before 9.2.0 judged none of them before a row reached it, so a
//! statement replayed from its log is refused by no entry point here.

use alloc::vec::Vec;

use spg_sql::ast::{BinOp, Expr, Literal, SelectItem, SelectStatement};
use spg_storage::{Catalog, ColumnSchema, DataType};

use crate::{EngineError, eval::EvalError};

mod arithmetic;
mod at_time_zone;
pub(crate) mod constant_calls;
mod constructs;
mod enum_label;
mod enums;
mod explicit_operators;
mod level;
mod no_operators;
mod operators;
mod regex_operands;
mod subqueries;
mod subquery_compare;
mod user_calls;
pub use constant_calls::written_call_refusal;
pub(crate) use constructs::{boolean, made_here};
pub(crate) use level::check_after_from;
pub(crate) use operators::{literal_after, read_as};

/// Check every expression of `stmt` at its own level against `cols`, then
/// each subquery in its own scope (see [`subqueries`]).
pub(crate) fn check(
    stmt: &SelectStatement,
    cols: &[ColumnSchema],
    cat: &Catalog,
    mysql: bool,
) -> Result<(), EngineError> {
    if crate::replay_mode::older_release() {
        return Ok(());
    }
    check_level(stmt, cols, cat, mysql, true)?;
    subqueries::check(stmt, cat, mysql, None)
}

/// The same without the subqueries. A `$n` of a query inside another one
/// is not typed from that query alone (`own_params` false): its declared
/// type is the statement's.
pub(crate) fn check_level(
    stmt: &SelectStatement,
    cols: &[ColumnSchema],
    cat: &Catalog,
    mysql: bool,
    own_params: bool,
) -> Result<(), EngineError> {
    check_level_of(stmt, stmt, cols, cat, mysql, own_params)
}

/// The expressions of `stmt`'s own level, in the order of its text except
/// that HAVING precedes GROUP BY: a key written as a position holds a copy of
/// its item, a call the text does not have, and is counted late.
fn as_counted(stmt: &SelectStatement) -> impl Iterator<Item = &Expr> {
    let items = stmt.items.iter().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    let joins = stmt.from.iter().flat_map(|f| &f.joins);
    items
        .chain(joins.filter_map(|j| j.on.as_ref()))
        .chain(&stmt.where_)
        .chain(&stmt.having)
        .chain(stmt.group_by.iter().flatten())
        .chain(stmt.order_by.iter().map(|o| &o.expr))
}

/// [`check_level`] of `stmt`, a part of the level `whole`: a refused call is
/// counted among the calls of `whole`, which the client's text holds.
pub(crate) fn check_level_of(
    whole: &SelectStatement,
    stmt: &SelectStatement,
    cols: &[ColumnSchema],
    cat: &Catalog,
    mysql: bool,
    own_params: bool,
) -> Result<(), EngineError> {
    if crate::replay_mode::older_release() {
        return Ok(());
    }
    let cols = &*crate::describe::columns::with_copies(whole, cols, cat);
    let pg = (!mysql).then_some(cat);
    let mut doubtful = Vec::new();
    let items = stmt.items.iter().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    let ons = stmt
        .from
        .iter()
        .flat_map(|f| f.joins.iter().filter_map(|j| j.on.as_ref()));
    let clauses = (stmt.where_.iter().chain(ons))
        .chain(&stmt.having)
        .chain(stmt.group_by.iter().flatten())
        .chain(stmt.order_by.iter().map(|o| &o.expr));
    let located = |err| user_calls::located(err, as_counted(whole), cols, cat);
    for e in items.chain(clauses) {
        visit(e, cols, pg, &mut doubtful).map_err(located)?;
        enums::check(e, cols, cat)?;
        let substituted = crate::unread::outer_checked::active();
        if !mysql && !substituted {
            constructs::check(e, cols, cat)?;
        }
    }
    // a call no form takes, then the operators over their operand types, then
    // a comparison whose operand types do not plainly unify, asked of the
    // evaluator, which refuses what a row would: inner refusals first, as PG analyses it
    let sampled = |call: bool| {
        let doubtful = doubtful.iter().filter(move |(resolved, e)| {
            !resolved && matches!(e, Expr::FunctionCall { .. }) == call
        });
        // one judged by its types alone is refused in its turn, and never run
        let by_type = |e: &Expr| match constant_calls::refusal(e, cat).filter(|_| call) {
            Some(err) => Err(located(EngineError::Eval(err))),
            None => Ok(()),
        };
        let params = if own_params {
            crate::describe::params::select_data_types(stmt, cat)
        } else {
            Vec::new()
        };
        // a `$n` of a nested query is of the statement's declared type, not known here
        let known = |e: &&Expr| own_params || !has_placeholder(e);
        for (_, e) in doubtful {
            by_type(e)?;
            if !known(e) {
                continue;
            }
            if let Some(err) = crate::describe_sample::operator_refusal(e, cols, &params) {
                return Err(EngineError::Eval(err));
            }
        }
        Ok(())
    };
    sampled(true)?;
    resolve_operators(&doubtful, cols, cat)?;
    sampled(false)?;
    // an ORDER BY key carries its COLLATE beside the expression
    for o in stmt.order_by.iter().filter(|o| o.collation.is_some()) {
        collatable(&o.expr, cols, pg)?;
    }
    if !mysql {
        no_operators::keys(stmt, cols)?;
    }
    Ok(())
}

/// The same refusals for one expression a table stores (a CHECK, a
/// generated column) or an INSERT writes, over `cols`.
pub(crate) fn check_stored(
    e: &Expr,
    cols: &[ColumnSchema],
    cat: &Catalog,
    mysql: bool,
) -> Result<(), EngineError> {
    if crate::replay_mode::older_release() {
        return Ok(());
    }
    let mut pending = Vec::new();
    visit(e, cols, (!mysql).then_some(cat), &mut pending)?;
    let refused = |(_, e): &(bool, &Expr)| constant_calls::refusal(e, cat);
    if let Some(err) = pending.iter().find_map(refused) {
        return Err(EngineError::Eval(err));
    }
    resolve_operators(&pending, cols, cat)
}

/// The same for the values an INSERT writes, `rows` in the order written.
pub(crate) fn check_values(
    rows: &[Vec<Expr>],
    cat: &Catalog,
    mysql: bool,
) -> Result<(), EngineError> {
    if crate::replay_mode::older_release() {
        return Ok(());
    }
    let cells = rows.iter().flatten();
    for e in cells.clone() {
        if let Err(err) = check_stored(e, &[], cat, mysql) {
            return Err(user_calls::located(err, cells, &[], cat));
        }
    }
    Ok(())
}

/// The built-in calls over constants a MERGE's conditions and actions
/// hold, refused as a SELECT's are; a view's defaults are written in.
pub(crate) fn check_merge(
    stmt: &spg_sql::ast::MergeStatement,
    cat: &Catalog,
    mysql: bool,
) -> Result<(), EngineError> {
    use spg_sql::ast::MergeAction;
    if mysql || crate::replay_mode::older_release() {
        return Ok(());
    }
    let actions = stmt.clauses.iter().flat_map(|c| {
        let values: Vec<&Expr> = match &c.action {
            MergeAction::Insert { values, .. } => values.iter().collect(),
            MergeAction::Update { assignments } => assignments.iter().map(|(_, e)| e).collect(),
            MergeAction::Delete | MergeAction::DoNothing => Vec::new(),
        };
        c.condition.iter().chain(values)
    });
    let exprs = core::iter::once(&stmt.on).chain(actions);
    for e in exprs.clone() {
        let mut refused = None;
        crate::describe::walk_expr(e, &mut |n| {
            refused = refused.take().or_else(|| constant_calls::refusal(n, cat));
        });
        if let Some(err) = refused {
            let err = EngineError::Eval(err);
            return Err(user_calls::located(err, exprs, &[], cat));
        }
    }
    Ok(())
}

/// Each binary operator the walk set aside, resolved over its operand types.
fn resolve_operators(
    pending: &[(bool, &Expr)],
    cols: &[ColumnSchema],
    cat: &Catalog,
) -> Result<(), EngineError> {
    for (_, e) in pending.iter().filter(|(resolved, _)| *resolved) {
        match e {
            Expr::Binary { lhs, op, rhs } => {
                let at = |e| no_operators::at_operator(e, rhs);
                operators::check(lhs, *op, rhs, cols, cat).map_err(at)?;
                arithmetic::check(lhs, *op, rhs, cols, cat).map_err(at)?;
            }
            Expr::UserOperator { .. } => explicit_operators::check(e, cols, cat)?,
            _ => {}
        }
    }
    Ok(())
}

fn collatable(e: &Expr, cols: &[ColumnSchema], pg: Option<&Catalog>) -> Result<(), EngineError> {
    crate::collate_column::refuse_on_named_type(e, cols, pg)?;
    let user = pg.and_then(|cat| crate::range_user::projected(e, cols, cat));
    match user.map(|(_, t)| t).or_else(|| typed(e, cols)) {
        Some(t) if !crate::collate::is_collatable(&t) => Err(crate::collate::not_collatable_error(
            &crate::conversions::pg_type_name_for_error(t),
        )),
        _ => Ok(()),
    }
}

/// Only the nodes named here are walked; anything else is left alone,
/// so a node this walk does not know can never be refused. `pg` is the
/// catalog under the PostgreSQL dialect.
fn visit<'e>(
    e: &'e Expr,
    cols: &[ColumnSchema],
    pg: Option<&Catalog>,
    doubtful: &mut Vec<(bool, &'e Expr)>,
) -> Result<(), EngineError> {
    match e {
        Expr::Collate { expr, .. } => {
            collatable(expr, cols, pg)?;
            visit(expr, cols, pg, doubtful)
        }
        Expr::Binary { lhs, op, rhs } => {
            let comparison = matches!(
                op,
                BinOp::Eq | BinOp::NotEq | BinOp::Lt | BinOp::LtEq | BinOp::Gt | BinOp::GtEq
            );
            let at = |e| no_operators::at_operator(e, rhs);
            if pg.is_some() {
                no_operators::comparison(lhs, *op, rhs, cols).map_err(at)?;
                crate::record_compare::refuse_constants(*op, lhs, rhs)?;
            }
            if comparison
                && pg.is_some()
                && let (Some(l), Some(r)) = (inferred(lhs, cols), inferred(rhs, cols))
                && !crate::conversions::types_unify(l, r)
            {
                doubtful.push((false, e));
            }
            if matches!(op, BinOp::Concat) {
                char_concat(lhs, rhs, cols).map_err(at)?;
                text_array_concat(lhs, rhs, cols).map_err(at)?;
            }
            visit(lhs, cols, pg, doubtful)?;
            visit(rhs, cols, pg, doubtful)?;
            // after its operands, so an operand's own operator resolves first
            if pg.is_some() {
                doubtful.push((true, e));
            }
            Ok(())
        }
        Expr::UserOperator {
            name, left, right, ..
        } if pg.is_some() && explicit_operators::is_catalog(name) => {
            if let Some(left) = left {
                visit(left, cols, pg, doubtful)?;
            }
            visit(right, cols, pg, doubtful)?;
            doubtful.push((true, e));
            Ok(())
        }
        Expr::Unary { op, expr } => {
            if let Some(cat) = pg {
                arithmetic::check_unary(*op, expr, cols, cat)?;
            }
            visit(expr, cols, pg, doubtful)
        }
        Expr::InList {
            expr,
            list,
            negated,
        } => {
            let op = if *negated { BinOp::NotEq } else { BinOp::Eq };
            for item in list {
                if pg.is_some() {
                    no_operators::comparison(expr, op, item, cols)?;
                }
                visit(item, cols, pg, doubtful)?;
            }
            visit(expr, cols, pg, doubtful)
        }
        Expr::Cast { expr, .. } | Expr::IsNull { expr, .. } => visit(expr, cols, pg, doubtful),
        Expr::InSubquery { .. } | Expr::RowInSubquery { .. } | Expr::RowCmpSubquery { .. } => {
            pg.map_or(Ok(()), |cat| subquery_compare::check(e, cols, cat))
        }
        Expr::FunctionCall { name, args, syntax } => {
            at_time_zone::check(e, cols)?;
            regex_operands::check(e, cols, pg)?;
            // a built-in over a column refuses what a row would; constants are not run
            let mut over_a_column = false;
            for a in args.iter() {
                crate::describe::walk_expr(a, &mut |n| {
                    over_a_column |= matches!(n, Expr::Column(_));
                });
            }
            if let Some(cat) = pg
                && over_a_column
                && !spg_sql::namespace::is_qualified(name)
                && crate::eval::arity::KNOWN_FUNCTION_NAMES
                    .binary_search(&name.to_ascii_lowercase().as_str())
                    .is_ok()
                && cat.functions_on_path(name).is_empty()
            {
                doubtful.push((false, e));
            }
            args.iter().try_for_each(|a| visit(a, cols, pg, doubtful))?;
            if pg.is_some_and(|cat| constant_calls::refusal(e, cat).is_some()) {
                doubtful.push((false, e));
            }
            // a user function's overloads, after the arguments' own calls;
            // `pg_catalog.f` is the built-in
            let written = syntax.is_written();
            pg.filter(|_| written)
                .map_or(Ok(()), |cat| user_calls::check(name, args, cols, cat))
        }
        _ => Ok(()),
    }
}

/// The declared type of `e`; an untyped string literal or NULL has none yet.
fn typed(e: &Expr, cols: &[ColumnSchema]) -> Option<DataType> {
    // a parameter's type is declared with the statement, not known here
    if has_placeholder(e) {
        return None;
    }
    inferred(e, cols)
}

/// The type of `e` with each `$n` of the type its use infers (`$1 - 1` is an
/// integer); the evaluator judges it against the declared types.
fn inferred(e: &Expr, cols: &[ColumnSchema]) -> Option<DataType> {
    if matches!(e, Expr::Literal(Literal::String(_) | Literal::Null)) {
        return None;
    }
    crate::describe::describe_expr_type(e, cols)
}

fn has_placeholder(e: &Expr) -> bool {
    let mut bound = false;
    crate::describe::walk_expr(e, &mut |n| bound |= matches!(n, Expr::Placeholder(_)));
    bound
}

/// `"char" || <string>` matches both `anynonarray || text` and
/// `text || anynonarray`, so PostgreSQL cannot choose. A non-string other
/// side satisfies only one of them and is answered.
fn char_concat(lhs: &Expr, rhs: &Expr, cols: &[ColumnSchema]) -> Result<(), EngineError> {
    let side = |e: &Expr| -> Option<&'static str> {
        if matches!(e, Expr::Literal(Literal::String(_))) {
            return Some("unknown");
        }
        match typed(e, cols)? {
            DataType::Char1 => Some("\"char\""),
            DataType::Text => Some("text"),
            DataType::Varchar(_) => Some("character varying"),
            DataType::Char(_) => Some("character"),
            DataType::Name => Some("name"),
            _ => None,
        }
    };
    let (Some(l), Some(r)) = (side(lhs), side(rhs)) else {
        return Ok(());
    };
    if l != "\"char\"" && r != "\"char\"" {
        return Ok(());
    }
    Err(EngineError::Eval(EvalError::TypeMismatch {
        detail: alloc::format!(
            "operator is not unique: {l} || {r}\nHINT:  Could not choose a best candidate \
             operator. You might need to add explicit type casts."
        ),
    }))
}

fn is_text(t: DataType) -> bool {
    matches!(
        t,
        DataType::Text | DataType::Varchar(_) | DataType::Char(_) | DataType::Name
    )
}

/// Typed text beside an array of anything but text matches neither
/// `text || anynonarray` nor `anycompatible || anycompatiblearray`.
fn text_array_concat(lhs: &Expr, rhs: &Expr, cols: &[ColumnSchema]) -> Result<(), EngineError> {
    let (Some(l), Some(r)) = (typed(lhs, cols), typed(rhs, cols)) else {
        return Ok(());
    };
    let elem = |t: DataType| crate::conversions::array_element_type(t);
    let refused = match (elem(l), elem(r)) {
        (None, Some(e)) | (Some(e), None) => {
            let scalar = if elem(l).is_none() { l } else { r };
            is_text(scalar) && !is_text(e)
        }
        _ => false,
    };
    if !refused {
        return Ok(());
    }
    let name = |t: DataType| crate::eval::pg_typeof_name_for_datatype(t).unwrap_or("unknown");
    Err(EngineError::Eval(EvalError::TypeMismatch {
        detail: alloc::format!(
            "operator does not exist: {} || {}\nHINT:  No operator matches the given name and \
             argument types. You might need to add explicit type casts.",
            name(l),
            name(r)
        ),
    }))
}

/// The type of `-x` for an `x` of type `t`: its own, a time's the interval it casts to.
pub(crate) fn negated(t: DataType) -> DataType {
    if t == DataType::Time {
        DataType::Interval
    } else {
        t
    }
}
