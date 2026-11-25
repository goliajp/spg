//! Operations that need a collation to run, refused when their text
//! operands bring two different implicit ones, as PostgreSQL refuses them
//! on the first row they meet (42P22). A literal brings none, so the usual
//! `col = 'x'` never derives anything.

use spg_sql::ast::{BinOp, ColumnName, Expr};
use spg_storage::Value;

use super::{EvalContext, EvalError, find_column_pos};

/// What PostgreSQL's refusal names, for a call that needs a collation.
pub(crate) fn needed_by(name: &str) -> Option<&'static str> {
    if !matches!(name.len(), 5..=11) {
        return None;
    }
    Some(match name.to_ascii_lowercase().as_str() {
        "upper" => "upper() function",
        "lower" => "lower() function",
        "initcap" => "initcap() function",
        "regexp_like" => "regular expression",
        "position" | "strpos" | "replace" | "nullif" | "greatest" | "least" => "string comparison",
        _ => return None,
    })
}

fn constant(e: &Expr) -> bool {
    matches!(e, Expr::Literal(_) | Expr::Placeholder(_))
}

/// Whether `operands` bring two different implicit collations; MySQL
/// mixes collations by rules of its own.
pub(crate) fn conflict<'e>(
    operands: impl IntoIterator<Item = &'e Expr>,
    ctx: &EvalContext<'_>,
) -> bool {
    if ctx.mysql_dialect {
        return false;
    }
    let resolve = |c: &ColumnName| {
        let pos = find_column_pos(c, ctx)?;
        crate::collate_identity::of_column(ctx.columns.get(pos)?, ctx.catalog)
    };
    let domain = crate::ddl::domain_type::cast_to(ctx.catalog);
    operands
        .into_iter()
        .filter(|e| !constant(e))
        .map(|e| crate::collate_derive::derive_in(e, &resolve, &domain))
        .reduce(crate::collate_derive::Derived::combine_pub)
        .unwrap_or(crate::collate_derive::Derived::None)
        .conflict()
        .is_some()
}

pub(crate) fn refused(what: &str) -> EvalError {
    EvalError::Raised {
        sqlstate: "42P22".into(),
        message: alloc::format!(
            "could not determine which collation to use for {what}\nHINT:  Use the COLLATE \
             clause to set the collation explicitly."
        ),
    }
}

/// `Err` when `operands` conflict where `what` needs a collation.
pub(crate) fn check<'e>(
    what: &str,
    operands: impl IntoIterator<Item = &'e Expr>,
    ctx: &EvalContext<'_>,
) -> Result<(), EvalError> {
    if conflict(operands, ctx) {
        return Err(refused(what));
    }
    Ok(())
}

/// What `e` would be refused for when it runs, for the compiler to leave
/// such a node to the interpreter, which raises the refusal per row.
pub(crate) fn refused_at_run(e: &Expr, ctx: &EvalContext<'_>) -> bool {
    match e {
        Expr::Binary {
            lhs,
            op:
                BinOp::Eq
                | BinOp::NotEq
                | BinOp::Lt
                | BinOp::LtEq
                | BinOp::Gt
                | BinOp::GtEq
                | BinOp::IsDistinctFrom
                | BinOp::IsNotDistinctFrom,
            rhs,
        } => conflict([&**lhs, &**rhs], ctx),
        Expr::Like { expr, pattern, .. } => conflict([&**expr, &**pattern], ctx),
        Expr::InList { expr, list, .. } => conflict(core::iter::once(&**expr).chain(list), ctx),
        Expr::AnyAll { expr, array, .. } => conflict([&**expr, &**array], ctx),
        Expr::Case {
            operand: Some(operand),
            branches,
            ..
        } => branches.iter().any(|(w, _)| conflict([&**operand, w], ctx)),
        Expr::FunctionCall { name, args, .. } => {
            needed_by(name).is_some() && conflict(args.iter(), ctx)
        }
        _ => false,
    }
}

/// The comparison a declared collation gives two text operands, for the
/// ordering operators only (PG18's `en_US.utf8` is deterministic, so
/// equality keeps byte-equality's answer, and is only refused when its
/// operands conflict). Out of line, so `eval_expr`'s recursion frame does
/// not grow.
#[inline(never)]
pub(super) fn compare_hook(
    op: BinOp,
    lhs: &Expr,
    rhs: &Expr,
    l: &Value<'_>,
    r: &Value<'_>,
    ctx: &EvalContext<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    let ordering = matches!(op, BinOp::Lt | BinOp::LtEq | BinOp::Gt | BinOp::GtEq);
    // a literal beside a literal or a lone column brings one collation at most
    let constant = |e: &Expr| matches!(e, Expr::Literal(_) | Expr::Placeholder(_));
    let plain = |e: &Expr| constant(e) || matches!(e, Expr::Column(_));
    let one_at_most = (constant(lhs) && plain(rhs)) || (plain(lhs) && constant(rhs));
    let equality = matches!(op, BinOp::Eq | BinOp::NotEq) && !ctx.mysql_dialect;
    if !ordering && (!equality || one_at_most) {
        return None;
    }
    let (Value::Text(a), Value::Text(b)) = (l, r) else {
        return None;
    };
    let resolve = |c: &spg_sql::ast::ColumnName| -> Option<alloc::string::String> {
        let pos = find_column_pos(c, ctx)?;
        crate::collate_identity::of_column(ctx.columns.get(pos)?, ctx.catalog)
    };
    let domain = crate::ddl::domain_type::cast_to(ctx.catalog);
    let derived = crate::collate_derive::derive_in(lhs, &resolve, &domain)
        .combine_pub(crate::collate_derive::derive_in(rhs, &resolve, &domain));
    if derived.conflict().is_some() {
        return Some(Err(refused("string comparison")));
    }
    if !ordering {
        return None;
    }
    // The database's collation applies when neither side declares one
    // (ordering only; padding is decided in `text_compare_of`). An operand
    // written as `BINARY x`, `CAST(x AS BINARY)` or `x COLLATE utf8mb4_bin`
    // asks for byte order and ends the chain; a column whose stored
    // collation is `Binary` does not, since that is the default.
    if crate::eval::is_binary_coerced(lhs) || crate::eval::is_binary_coerced(rhs) {
        return None;
    }
    // 9.0.1 — an operand whose collation comes from a TYPE that
    // collates as `C` ends the chain the same way, and it takes the
    // comparison with it: PostgreSQL 18.6 answers `f` to all three of
    // `'tj'::name < 't_pkey'::name`, `< 't_pkey'` and `< 't_pkey'::text`
    // where `'tj'::text < 't_pkey'::text` is `t`. A name DECLARED on an
    // operand still wins — it is what `derived` carries, checked first.
    if derived.name().is_none()
        && [lhs, rhs]
            .iter()
            .any(|e| crate::orderby::term_collation_is_type_c(e, ctx))
    {
        return None;
    }
    // The session's collation sits between the operands' and the
    // database's; a byte-wise session ends the chain, handing the
    // comparison back to byte order as `utf8mb4_bin` means.
    let session = ctx
        .mysql_dialect
        .then(|| crate::eval::resolve::session_collation_name(ctx))
        .flatten();
    if derived.name().is_none() && session.as_deref().is_some_and(crate::collate::is_byte_wise) {
        return None;
    }
    let db = ctx
        .database_collation()
        .filter(|d| !crate::collate::is_byte_wise(d));
    let named = derived.name().map(crate::collate_identity::performed);
    let ord = crate::collate::compare(named.or(session.as_deref()).or(db)?, a, b)?;
    let b = match op {
        BinOp::Lt => ord == core::cmp::Ordering::Less,
        BinOp::LtEq => ord != core::cmp::Ordering::Greater,
        BinOp::Gt => ord == core::cmp::Ordering::Greater,
        BinOp::GtEq => ord != core::cmp::Ordering::Less,
        _ => return None,
    };
    Some(Ok(Value::Bool(b)))
}

/// v7.39 (round 693) — the collation `least`/`greatest` should compare by,
/// derived across every argument the same way a comparison's two operands
/// are. `None` keeps byte order, which is right for arguments that declare
/// nothing.
#[inline(never)]
pub(super) fn greatest_least_collation(
    args: &[Expr],
    ctx: &EvalContext<'_>,
) -> Option<alloc::string::String> {
    let resolve = |c: &spg_sql::ast::ColumnName| -> Option<alloc::string::String> {
        let pos = find_column_pos(c, ctx)?;
        crate::collate_identity::of_column(ctx.columns.get(pos)?, ctx.catalog)
    };
    let domain = crate::ddl::domain_type::cast_to(ctx.catalog);
    let derived = args
        .iter()
        .map(|a| crate::collate_derive::derive_in(a, &resolve, &domain))
        .reduce(crate::collate_derive::Derived::combine_pub)
        .unwrap_or(crate::collate_derive::Derived::None);
    derived
        .name()
        .map(crate::collate_identity::performed)
        .filter(|n| crate::collate::is_supported(n))
        .map(alloc::string::ToString::to_string)
}
