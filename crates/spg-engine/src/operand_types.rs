//! Refusals PostgreSQL makes from the declared types of an expression's
//! operands, before any row is read: a `COLLATE` on a type that takes no
//! collation, and `||` between `"char"` and another string type. Both
//! were raised per row or not at all, so over an empty table SPG answered
//! where PostgreSQL 18.6 refuses, and a `name` operand was named `text`.

use alloc::vec::Vec;

use spg_sql::ast::{BinOp, Expr, Literal, SelectItem, SelectStatement};
use spg_storage::{Catalog, ColumnSchema, DataType};

use crate::EngineError;
use crate::eval::EvalError;

mod arithmetic;
mod enums;
mod no_operators;

/// Check every expression of `stmt` at its own level against `cols`. A
/// subquery is not entered: its names resolve in its own scope, and
/// reading them against the outer one could refuse a valid statement.
pub(crate) fn check(
    stmt: &SelectStatement,
    cols: &[ColumnSchema],
    cat: &Catalog,
    mysql: bool,
) -> Result<(), EngineError> {
    let cols = &*crate::describe::columns::with_copies(stmt, cols, cat);
    let pg = (!mysql).then_some(cat);
    let mut doubtful = Vec::new();
    let items = stmt.items.iter().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    let clauses = stmt
        .where_
        .iter()
        .chain(&stmt.having)
        .chain(stmt.group_by.iter().flatten())
        .chain(stmt.order_by.iter().map(|o| &o.expr));
    for e in items.chain(clauses) {
        visit(e, cols, pg, &mut doubtful)?;
        enums::check(e, cols, cat)?;
    }
    // a comparison whose operand types do not plainly unify is asked of the
    // evaluator, which refuses what a row would
    if !doubtful.is_empty() {
        let params = crate::describe::params::select_data_types(stmt, cat);
        for e in doubtful {
            if let Some(err) = crate::describe_sample::operator_refusal(e, cols, &params) {
                return Err(EngineError::Eval(err));
            }
        }
    }
    // an ORDER BY key carries its COLLATE beside the expression
    for o in stmt.order_by.iter().filter(|o| o.collation.is_some()) {
        collatable(&o.expr, cols)?;
    }
    if !mysql {
        for o in &stmt.order_by {
            no_operators::order_key(&o.expr, cols)?;
        }
        // every set operation but UNION ALL compares whole rows
        let deduped = stmt.distinct
            || (stmt.unions.iter()).any(|(k, _)| !matches!(k, spg_sql::ast::UnionKind::All));
        let distinct = stmt.items.iter().filter(|_| deduped);
        let distinct = distinct.filter_map(|i| match i {
            SelectItem::Expr { expr, .. } => Some(expr),
            _ => None,
        });
        for e in stmt.group_by.iter().flatten().chain(distinct) {
            no_operators::equality_key(e, cols)?;
        }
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
    visit(e, cols, (!mysql).then_some(cat), &mut Vec::new())
}

fn collatable(e: &Expr, cols: &[ColumnSchema]) -> Result<(), EngineError> {
    match typed(e, cols) {
        Some(t) if !crate::collate::is_collatable(&t) => Err(crate::collate::not_collatable_error(
            crate::eval::pg_typeof_name_for_datatype(t).unwrap_or("unknown"),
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
    doubtful: &mut Vec<&'e Expr>,
) -> Result<(), EngineError> {
    match e {
        Expr::Collate { expr, .. } => {
            collatable(expr, cols)?;
            visit(expr, cols, pg, doubtful)
        }
        Expr::Binary { lhs, op, rhs } => {
            let comparison = matches!(
                op,
                BinOp::Eq | BinOp::NotEq | BinOp::Lt | BinOp::LtEq | BinOp::Gt | BinOp::GtEq
            );
            if pg.is_some() {
                no_operators::comparison(lhs, *op, rhs, cols)?;
            }
            if comparison
                && pg.is_some()
                && let (Some(l), Some(r)) = (typed(lhs, cols), typed(rhs, cols))
                && !crate::conversions::types_unify(l, r)
            {
                doubtful.push(e);
            }
            if matches!(op, BinOp::Concat) {
                char_concat(lhs, rhs, cols)?;
                text_array_concat(lhs, rhs, cols)?;
            }
            if matches!(op, BinOp::Sub) {
                date_minus_unknown(lhs, rhs, cols)?;
            }
            if matches!(op, BinOp::Add) {
                date_plus_unknown(lhs, rhs, cols)?;
            }
            if let Some(cat) = pg {
                arithmetic::check(lhs, *op, rhs, cols, cat)?;
            }
            visit(lhs, cols, pg, doubtful)?;
            visit(rhs, cols, pg, doubtful)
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
        Expr::FunctionCall { name, args, .. } => {
            // a built-in over a column no user function shadows refuses what a row
            // would (`abs(text)`); constants alone are not sampled, that runs them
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
                doubtful.push(e);
            }
            args.iter().try_for_each(|a| visit(a, cols, pg, doubtful))
        }
        _ => Ok(()),
    }
}

/// The declared type of `e`; an untyped string literal or NULL has none yet.
fn typed(e: &Expr, cols: &[ColumnSchema]) -> Option<DataType> {
    if matches!(e, Expr::Literal(Literal::String(_) | Literal::Null)) {
        return None;
    }
    crate::describe::describe_expr_type(e, cols)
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

/// `date + 'x'`: an untyped literal could be an integer, an interval or a
/// time, so PostgreSQL cannot choose.
fn date_plus_unknown(lhs: &Expr, rhs: &Expr, cols: &[ColumnSchema]) -> Result<(), EngineError> {
    let unknown = |e: &Expr| matches!(e, Expr::Literal(Literal::String(_)));
    let date = |e: &Expr| typed(e, cols) == Some(DataType::Date);
    let (l, r) = if date(lhs) && unknown(rhs) {
        ("date", "unknown")
    } else if unknown(lhs) && date(rhs) {
        ("unknown", "date")
    } else {
        return Ok(());
    };
    Err(EngineError::Eval(EvalError::TypeMismatch {
        detail: alloc::format!(
            "operator is not unique: {l} + {r}\nHINT:  Could not choose a best candidate \
             operator. You might need to add explicit type casts."
        ),
    }))
}

/// `date - 'x'`: the untyped literal is read as a date (`date - date` is
/// the only candidate of its own type), so text that is no date fails as
/// date input.
fn date_minus_unknown(lhs: &Expr, rhs: &Expr, cols: &[ColumnSchema]) -> Result<(), EngineError> {
    let date = |e: &Expr| typed(e, cols) == Some(DataType::Date);
    let text = match (lhs, rhs) {
        (l, Expr::Literal(Literal::String(s))) if date(l) => s,
        (Expr::Literal(Literal::String(s)), r) if date(r) => s,
        _ => return Ok(()),
    };
    crate::eval::cast::cast_value_ref_in(
        spg_storage::Value::text(text.clone()),
        &spg_sql::ast::CastTarget::Date,
        false,
    )
    .map(|_| ())
    .map_err(EngineError::Eval)
}
