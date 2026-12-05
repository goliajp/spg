//! `char(n)` compared with a `text` operand resolves, as PostgreSQL 18.6
//! resolves it, to text's operator: the bpchar side is cast to text, which
//! drops its trailing blanks, and the text side keeps its own
//! (`'ab'::char(5) = 'ab '::text` is false). Beside an untyped literal or a
//! varchar the comparison stays bpchar's, blind to trailing blanks; LIKE
//! keeps the padding.

use spg_sql::ast::{BinOp, Expr};
use spg_storage::{DataType, Value};

use super::EvalContext;

/// Is this a bpchar beside a text value, the only pairing that can change?
pub(super) fn pair(l: &Value<'_>, r: &Value<'_>) -> bool {
    matches!(
        (l, r),
        (Value::BpChar(_), Value::Text(_)) | (Value::Text(_), Value::BpChar(_))
    )
}

fn compares(op: BinOp) -> bool {
    matches!(
        op,
        BinOp::Eq
            | BinOp::NotEq
            | BinOp::Lt
            | BinOp::LtEq
            | BinOp::Gt
            | BinOp::GtEq
            | BinOp::IsDistinctFrom
            | BinOp::IsNotDistinctFrom
    )
}

/// `x COLLATE c` has the type of `x`; an untyped literal stays untyped
fn uncollated(e: &Expr) -> &Expr {
    match e {
        Expr::Collate { expr, .. } => uncollated(expr),
        _ => e,
    }
}

fn text_typed(e: &Expr, ctx: &EvalContext<'_>) -> bool {
    let e = uncollated(e);
    !super::is_unknown_string_literal(e)
        && crate::describe::describe_expr_type(e, ctx.columns) == Some(DataType::Text)
}

fn char_typed(e: &Expr, ctx: &EvalContext<'_>) -> bool {
    matches!(
        crate::describe::describe_expr_type(uncollated(e), ctx.columns),
        Some(DataType::Char(_))
    )
}

/// Does this comparison cast a char(n) side to text? Decided from the
/// expressions alone, for the compiled predicate, which then leaves the
/// comparison to the tree evaluator.
pub(super) fn casts(op: BinOp, lhs: &Expr, rhs: &Expr, ctx: &EvalContext<'_>) -> bool {
    !ctx.mysql_dialect
        && compares(op)
        && ((char_typed(lhs, ctx) && text_typed(rhs, ctx))
            || (text_typed(lhs, ctx) && char_typed(rhs, ctx)))
}

/// The same for `x op ANY|ALL (array)`: a char(n) `x` against a text array.
pub(super) fn any_casts(expr: &Expr, array: &Expr, ctx: &EvalContext<'_>) -> bool {
    !ctx.mysql_dialect && char_typed(expr, ctx) && text_array(array, ctx)
}

fn text_array(array: &Expr, ctx: &EvalContext<'_>) -> bool {
    !super::is_unknown_string_literal(array)
        && crate::describe::describe_expr_type(array, ctx.columns) == Some(DataType::TextArray)
}

/// The left operand of `x op ANY|ALL (array)`, cast to text when it is a
/// bpchar and the array is of text.
pub(super) fn beside_array(
    array: &Expr,
    v: Value<'static>,
    ctx: &EvalContext<'_>,
) -> Value<'static> {
    match &v {
        Value::BpChar(s) if !ctx.mysql_dialect && text_array(array, ctx) => unpadded(s),
        _ => v,
    }
}

/// An element of an IN list or IN subquery beside a text needle: a bpchar
/// one is cast to text, so the needle's own trailing blanks count.
pub(crate) fn beside_text_needle(
    needle_expr: &Expr,
    needle: &Value<'_>,
    item: Value<'static>,
    ctx: &EvalContext<'_>,
) -> Value<'static> {
    match &item {
        Value::BpChar(s)
            if !ctx.mysql_dialect
                && matches!(needle, Value::Text(_))
                && text_typed(needle_expr, ctx) =>
        {
            unpadded(s)
        }
        _ => item,
    }
}

fn unpadded(s: &str) -> Value<'static> {
    Value::text(alloc::string::ToString::to_string(s.trim_end_matches(' ')))
}

/// A comparison's two operands, the bpchar one cast to text when the other
/// is of type text, then the collation's fold.
pub(super) fn fold_for_compare(
    op: BinOp,
    lhs: &Expr,
    rhs: &Expr,
    l: Value<'static>,
    r: Value<'static>,
    ctx: &EvalContext<'_>,
) -> (Value<'static>, Value<'static>) {
    let (l, r) = match (&l, &r) {
        _ if ctx.mysql_dialect || !compares(op) => (l, r),
        (Value::BpChar(s), Value::Text(_)) if text_typed(rhs, ctx) => (unpadded(s), r),
        (Value::Text(_), Value::BpChar(s)) if text_typed(lhs, ctx) => (l, unpadded(s)),
        _ => (l, r),
    };
    super::resolve::collation_fold_for_compare(op, lhs, rhs, l, r, ctx)
}
