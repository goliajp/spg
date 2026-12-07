//! A comparison of two rows, `(a, c) > (1, 2)`, as PostgreSQL 18.6 makes
//! it: pair by pair, stopping at the first pair that is not equal, which
//! decides (NULL when either of its entries is), each entry evaluated at
//! most once and only when the pairs before it were equal.
//!
//! The parser keeps such a comparison whole (two `ROW(…)`s). Before a
//! statement runs it is expanded into its pairs' comparisons
//! (`a > 1 OR (a = 1 AND c > 2)`), which the planner seeks an index with,
//! wherever reading an entry twice cannot be seen: no entry calls a
//! volatile function or holds a subquery. MySQL ordering comparisons and
//! comparisons with observable evaluation are kept whole.

use alloc::boxed::Box;

use spg_sql::ast::{BinOp, CastTarget, Expr, Statement};
use spg_storage::{Catalog, Row, Value};

use crate::eval::{EvalContext, EvalError, eval_expr};

fn invalid_date_row_operand(expr: &Expr) -> bool {
    matches!(expr, Expr::Cast { expr, target: CastTarget::Date }
        if matches!(expr.as_ref(), Expr::FunctionCall { name, syntax, .. }
            if crate::eval::mysql_temporal_cmp::is_invalid_date_row_bind(name, *syntax)))
}

type Rows<'a> = (&'a [Expr], BinOp, &'a [Expr]);

/// The rows and operator of `lhs op rhs` when it is a kept row comparison.
pub(crate) fn kept<'a>(op: BinOp, lhs: &'a Expr, rhs: &'a Expr) -> Option<Rows<'a>> {
    spg_sql::ast::row_compare::row_comparison_sides(lhs, op, rhs)
}

/// The pairs of a kept row comparison `lhs op rhs`, each to take the casts
/// it would as a comparison of its own.
pub(crate) fn pairs_mut<'a>(
    op: BinOp,
    lhs: &'a mut Expr,
    rhs: &'a mut Expr,
) -> Option<impl Iterator<Item = (&'a mut Expr, &'a mut Expr)>> {
    kept(op, lhs, rhs)?;
    match (lhs, rhs) {
        (Expr::FunctionCall { args: l, .. }, Expr::FunctionCall { args: r, .. }) => {
            Some(l.iter_mut().zip(r.iter_mut()))
        }
        _ => None,
    }
}

/// Whether evaluating `e` twice could be seen: it calls a volatile
/// function (a user function by its declaration) or holds a subquery.
fn read_once(e: &Expr, cat: Option<&Catalog>) -> bool {
    e.for_each_node::<()>(
        &mut |n| {
            if invalid_date_row_operand(n) {
                return Err(());
            }
            if let Expr::FunctionCall { name, .. } = n {
                let made = cat.map(|c| c.functions_on_path(name)).unwrap_or_default();
                // a sequence call is marked as its draw before it runs
                let draw = [
                    crate::stmt_sequences::NEXTVAL_DRAW,
                    crate::stmt_sequences::SETVAL_DRAW,
                ];
                let volatile = if draw.contains(&name.as_str()) {
                    true
                } else if made.is_empty() {
                    crate::system_catalog::proc_attrs::is_volatile_builtin(name)
                } else {
                    made.iter()
                        .any(|f| f.volatility == spg_storage::FN_VOLATILE)
                };
                if volatile {
                    return Err(());
                }
            }
            Ok(())
        },
        &mut |_| Err(()),
    )
    .is_err()
}

/// Expand every kept row comparison in `stmt` whose entries may be read twice.
pub(crate) fn expand_statement(cat: &Catalog, stmt: &mut Statement, mysql: bool) {
    let mut f = |e: &mut Expr| {
        expand(cat, e, mysql);
        Ok(())
    };
    let _ = match stmt {
        Statement::Select(s) => crate::substitute::walk_select_exprs_mut(s, &mut f),
        Statement::Insert(i) => crate::substitute::walk_insert_exprs_mut(i, &mut f),
        Statement::Update(u) => crate::substitute::walk_update_exprs_mut(u, &mut f),
        Statement::Delete(d) => crate::substitute::walk_delete_exprs_mut(d, &mut f),
        Statement::Merge(m) => crate::substitute::walk_merge_exprs_mut(m, &mut f),
        Statement::Explain(x) => {
            expand_statement(cat, &mut x.inner, mysql);
            Ok(())
        }
        _ => Ok(()),
    };
}

fn expand(cat: &Catalog, e: &mut Expr, mysql: bool) {
    let Ok(()) = e.for_each_node_mut::<core::convert::Infallible>(
        &mut |n| {
            if let Some((l, op, r)) = spg_sql::ast::row_compare::row_comparison_parts(n)
                && (!mysql || op == BinOp::Eq)
                && !l.iter().chain(r).any(|x| read_once(x, Some(cat)))
                && let Some(each) = spg_sql::ast::row_compare::row_comparison_expanded(n)
            {
                *n = each;
            }
            Ok(())
        },
        &mut |sub| {
            let _ = crate::substitute::walk_select_exprs_mut(sub, &mut |e| {
                expand(cat, e, mysql);
                Ok(())
            });
            Ok(())
        },
    );
}

/// `l op r` of a subquery's row `r`: kept whole where an entry of `l` is read
/// once, else its pairs' comparisons.
pub(crate) fn compare(
    cat: &Catalog,
    l: &[Expr],
    op: BinOp,
    r: &[Expr],
    mysql: bool,
) -> Option<Expr> {
    let mut e = spg_sql::ast::row_comparison(l, op, r)?;
    expand(cat, &mut e, mysql);
    Some(e)
}

/// An entry as the expression a pair compares: its value, when reading it
/// again could be seen.
fn entry(e: &Expr, row: &Row<'static>, ctx: &EvalContext<'_>) -> Result<Expr, EvalError> {
    if !read_once(e, ctx.catalog) {
        return Ok(e.clone());
    }
    let v = eval_expr(e, row, ctx)?;
    let text = matches!(v, Value::Text(_));
    let lit = crate::substitute::value_to_literal_expr(v).map_err(|e| match e {
        crate::EngineError::Eval(e) => e,
        other => EvalError::TypeMismatch {
            detail: alloc::format!("{other}"),
        },
    })?;
    Ok(if text {
        Expr::Cast {
            expr: Box::new(lit),
            target: spg_sql::ast::CastTarget::Text,
        }
    } else {
        lit
    })
}

/// The value of a kept row comparison.
pub(crate) fn eval(
    (l, op, r): Rows<'_>,
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    // each entry appears once among the equalities
    if op == BinOp::Eq {
        if ctx.mysql_dialect && l.iter().chain(r).any(invalid_date_row_operand) {
            return eval_mysql_bound_date_equality(l, r, row, ctx);
        }
        let each = spg_sql::ast::row_compare::row_expanded(l, op, r).expect("rows of one length");
        return eval_expr(&each, row, ctx);
    }
    if ctx.mysql_dialect {
        return crate::eval::mysql_row_order::eval(l, op, r, row, ctx);
    }
    let strict = if matches!(op, BinOp::Lt | BinOp::LtEq) {
        BinOp::Lt
    } else {
        BinOp::Gt
    };
    let last = l.len() - 1;
    for (i, (a, b)) in l.iter().zip(r).enumerate() {
        let (a, b) = (entry(a, row, ctx)?, entry(b, row, ctx)?);
        let pair = |op| Expr::Binary {
            lhs: Box::new(a.clone()),
            op,
            rhs: Box::new(b.clone()),
        };
        if i == last {
            return eval_expr(&pair(op), row, ctx);
        }
        let before = eval_expr(&pair(strict), row, ctx)?;
        if matches!(before, Value::Bool(true)) {
            return Ok(before);
        }
        let equal = eval_expr(&pair(BinOp::Eq), row, ctx)?;
        if before.is_null() || equal.is_null() {
            return Ok(Value::Null);
        }
        if !matches!(equal, Value::Bool(true)) {
            return Ok(Value::Bool(false));
        }
    }
    unreachable!("a kept row comparison has two or more pairs")
}

fn eval_mysql_bound_date_equality(
    left: &[Expr],
    right: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    // An earlier unequal pair leaves the bound DATE unread. An unknown pair
    // still allows a later unequal pair to decide the equality.
    let mut unknown = false;
    for (lhs, rhs) in left.iter().zip(right) {
        let comparison = Expr::Binary {
            lhs: Box::new(lhs.clone()),
            op: BinOp::Eq,
            rhs: Box::new(rhs.clone()),
        };
        match eval_expr(&comparison, row, ctx)? {
            Value::Bool(false) => return Ok(Value::Bool(false)),
            Value::Null => unknown = true,
            _ => {}
        }
    }
    Ok(if unknown {
        Value::Null
    } else {
        Value::Bool(true)
    })
}
