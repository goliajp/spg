//! A built-in operator's spelling (`+`, `=`, `||`) between operands a user
//! operator of that name takes exactly and no built-in one does: the user
//! operator answers, as PostgreSQL 18.6 resolves it.

use alloc::string::String;

use spg_sql::ast::{BinOp, Expr, UnOp};

use spg_storage::{Row, Value};

use crate::eval::{EvalContext, EvalError};

/// An operand's type as the choice sees it before it is evaluated.
enum Operand {
    /// an untyped string literal or NULL, which takes the operator's type
    Unknown,
    Known(String),
}

fn operand(e: &Expr, ctx: &EvalContext<'_>) -> Option<Operand> {
    let cat = ctx.catalog?;
    if let Some(n) = super::declared_user_type(e, ctx) {
        return cat.user_type_key(n).map(Operand::Known);
    }
    if matches!(
        e,
        Expr::Literal(spg_sql::ast::Literal::String(_) | spg_sql::ast::Literal::Null)
    ) {
        return Some(Operand::Unknown);
    }
    let ty = crate::describe::describe_expr_type(e, ctx.columns)?;
    Some(Operand::Known(crate::conversions::pg_type_name_for_error(
        ty,
    )))
}

/// The symbol a built-in binary operator is written with, for one a user
/// operator may share.
pub(crate) fn binary_symbol(op: BinOp) -> Option<String> {
    let s = alloc::format!("{op}");
    s.bytes()
        .all(|b| b"+-*/<>=~!@#%^&|?".contains(&b))
        .then_some(s)
}

pub(crate) fn prefix_symbol(op: UnOp) -> Option<&'static str> {
    match op {
        UnOp::Neg => Some("-"),
        UnOp::Plus => Some("+"),
        UnOp::BitNot => Some("~"),
        UnOp::Not => None,
    }
}

/// Whether a user operator answers `left sym right` (or `sym right`).
#[inline(never)]
fn claimed(sym: &str, left: Option<&Expr>, right: &Expr, ctx: &EvalContext<'_>) -> bool {
    decide(sym, left, right, ctx).is_some()
}

fn decide(sym: &str, left: Option<&Expr>, right: &Expr, ctx: &EvalContext<'_>) -> Option<()> {
    let ops = ctx.catalog?.operators_named(sym);
    if ops.is_empty() {
        return None;
    }
    let lt = match left {
        Some(e) => Some(operand(e, ctx)?),
        None => None,
    };
    let rt = operand(right, ctx)?;
    // two untyped operands are the built-in's to resolve
    if matches!(rt, Operand::Unknown) && lt.as_ref().is_none_or(|t| matches!(t, Operand::Unknown)) {
        return None;
    }
    let fits = |want: &str, got: &Operand| match got {
        Operand::Unknown => true,
        Operand::Known(g) => g == want,
    };
    let ((key, ..), _) = ops.iter().find(|((_, l, r), d)| {
        !d.function.is_empty()
            && fits(r, &rt)
            && match &lt {
                Some(t) => !l.is_empty() && fits(l, t),
                None => l.is_empty(),
            }
    })?;
    // a path listing pg_catalog after the operator's schema searches that
    // schema first, so its operator answers before a built-in one
    let schema = spg_sql::namespace::schema_of(key);
    if (ctx.catalog?.schemas_before_catalog().iter()).any(|s| s.eq_ignore_ascii_case(schema)) {
        return Some(());
    }
    // pg_catalog is searched first: a built-in one over exactly these
    // types keeps the expression, an untyped operand taken as the other's
    let oid = |t: &Operand, other: Option<&Operand>| match (t, other) {
        (Operand::Known(k), _) | (Operand::Unknown, Some(Operand::Known(k))) => {
            crate::conversions::regtype_name_to_oid(k)
        }
        (Operand::Unknown, _) => None,
    };
    // an untyped operand beside an extension's value reads as that extension's operator of
    // the name where it has one (`h -> 'k'` is hstore's), as a string constant resolves
    let extension_has = |t: &Operand| match t {
        Operand::Known(k) => crate::system_catalog::extension_operators::has_operator(k, sym),
        Operand::Unknown => false,
    };
    if (matches!(rt, Operand::Unknown) && lt.as_ref().is_some_and(extension_has))
        || (matches!(lt, Some(Operand::Unknown)) && extension_has(&rt))
    {
        return None;
    }
    let lo = lt.as_ref().map_or(Some(0), |l| oid(l, Some(&rt)));
    let ro = oid(&rt, lt.as_ref());
    let builtin = crate::system_catalog::builtin_operators()
        .any(|(_, n, l, r)| n == sym && Some(l) == lo && Some(r) == ro);
    (!builtin).then_some(())
}

/// Whether a user operator answers this built-in binary spelling.
pub(crate) fn binary_claimed(op: BinOp, lhs: &Expr, rhs: &Expr, ctx: &EvalContext<'_>) -> bool {
    ctx.catalog.is_some_and(|c| c.has_user_operators())
        && binary_symbol(op).is_some_and(|sym| claimed(&sym, Some(lhs), rhs, ctx))
}

/// Whether a user operator answers this built-in prefix spelling.
pub(crate) fn prefix_claimed(op: UnOp, expr: &Expr, ctx: &EvalContext<'_>) -> bool {
    ctx.catalog.is_some_and(|c| c.has_user_operators())
        && prefix_symbol(op).is_some_and(|sym| claimed(sym, None, expr, ctx))
}

/// `lhs op rhs` by the user operator [`binary_claimed`] found.
#[inline(never)]
pub(crate) fn eval_binary(
    op: BinOp,
    lhs: &Expr,
    rhs: &Expr,
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    super::eval(&alloc::format!("{op}"), Some(lhs), rhs, row, ctx)
}

/// `op expr` by the user operator [`prefix_claimed`] found.
#[inline(never)]
pub(crate) fn eval_prefix(
    op: UnOp,
    expr: &Expr,
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    super::eval(prefix_symbol(op).unwrap_or_default(), None, expr, row, ctx)
}
