//! The query of CREATE TABLE AS (and SELECT INTO) is simplified before it
//! runs, as PostgreSQL plans it, and the new table's columns take the
//! simplified types: `case when true then a else null end` over a
//! varchar(4) makes a varchar(4) column, not a varchar one. A CASE drops
//! the WHENs a constant rules out and stops at the first a constant
//! decides, and COALESCE drops its NULL constants. A materialized view's
//! columns, and a set operation's, are typed from the query as written.

use alloc::borrow::Cow;
use alloc::boxed::Box;

use spg_sql::ast::{
    BinOp, CreateMaterializedViewStatement, Expr, Literal, SelectItem, SelectStatement,
};
use spg_storage::{Row, Value};

use crate::eval::{self, EvalContext};

/// The query a CREATE TABLE AS or MATERIALIZED VIEW runs.
pub(crate) fn query<'s>(
    s: &'s CreateMaterializedViewStatement,
    coll: Option<&str>,
) -> Cow<'s, SelectStatement> {
    // a set operation's columns are typed from its branches as written
    if !s.as_plain_table || !s.body.unions.is_empty() {
        return Cow::Borrowed(&s.body);
    }
    let mut body = s.body.clone();
    simplify_items(&mut body, coll);
    Cow::Owned(body)
}

/// Simplify each select item of `body`, keeping the name it had.
fn simplify_items(body: &mut SelectStatement, coll: Option<&str>) {
    for item in &mut body.items {
        if let SelectItem::Expr { expr, alias } = item
            && let Some(simpler) = simplify(expr, coll)
        {
            alias.get_or_insert_with(|| crate::describe::pg_select_item_name(expr, &[]));
            *expr = simpler;
        }
    }
}

/// `e` simplified, or `None` when nothing changes.
fn simplify(e: &Expr, coll: Option<&str>) -> Option<Expr> {
    match e {
        Expr::Case {
            operand: None,
            branches,
            else_branch,
        } => {
            let mut kept = alloc::vec::Vec::new();
            let mut otherwise = else_branch.clone();
            for (when, then) in branches {
                match truth(when, coll) {
                    Some(true) => {
                        otherwise = Some(Box::new(then.clone()));
                        break;
                    }
                    Some(false) => {}
                    None => kept.push((when.clone(), then.clone())),
                }
            }
            if kept.len() == branches.len() && otherwise == *else_branch {
                return None;
            }
            let otherwise = otherwise.map(|o| simplify(&o, coll).unwrap_or(*o));
            // a bare NULL would lose the type the CASE resolved to
            Some(match (kept.is_empty(), otherwise) {
                (true, Some(o)) if !matches!(o, Expr::Literal(Literal::Null)) => o,
                (true, _) => return None,
                (false, otherwise) => Expr::Case {
                    operand: None,
                    branches: kept,
                    else_branch: otherwise.map(Box::new),
                },
            })
        }
        Expr::FunctionCall { name, args, .. }
            if name.eq_ignore_ascii_case("coalesce")
                && args
                    .iter()
                    .any(|a| matches!(a, Expr::Literal(Literal::Null))) =>
        {
            let mut kept: alloc::vec::Vec<Expr> = args
                .iter()
                .filter(|a| !matches!(a, Expr::Literal(Literal::Null)))
                .cloned()
                .collect();
            Some(match kept.len() {
                0 => return None,
                1 => kept.pop().map(|k| simplify(&k, coll).unwrap_or(k))?,
                _ => {
                    let mut call = e.clone();
                    if let Expr::FunctionCall { args, .. } = &mut call {
                        *args = kept;
                    }
                    call
                }
            })
        }
        _ => None,
    }
}

/// Whether a constant condition holds (NULL does not), or `None` when the
/// condition is not a constant.
fn truth(e: &Expr, coll: Option<&str>) -> Option<bool> {
    if let Expr::Literal(Literal::Bool(b)) = e {
        return Some(*b);
    }
    if matches!(e, Expr::Literal(Literal::Null)) {
        return Some(false);
    }
    let ctx = EvalContext::new(&[], None);
    let row = Row::new(alloc::vec::Vec::new());
    let constant = |e: &Expr| {
        crate::constfold::is_foldable(e)
            .then(|| eval::eval_expr(e, &row, &ctx).ok())
            .flatten()
    };
    // a comparison of two constants; text by the database's collation, and
    // not under MySQL (`coll` None), where 'a' = 'A'
    if let Expr::Binary { lhs, op, rhs } = e
        && matches!(
            op,
            BinOp::Eq | BinOp::NotEq | BinOp::Lt | BinOp::LtEq | BinOp::Gt | BinOp::GtEq
        )
    {
        match (constant(lhs)?, constant(rhs)?) {
            (Value::Text(a), Value::Text(b)) if !matches!(op, BinOp::Eq | BinOp::NotEq) => {
                let ord = crate::collate::compare(coll?, &a, &b)?;
                return Some(match op {
                    BinOp::Lt => ord.is_lt(),
                    BinOp::LtEq => ord.is_le(),
                    BinOp::Gt => ord.is_gt(),
                    _ => ord.is_ge(),
                });
            }
            (Value::Text(_), _) | (_, Value::Text(_)) if coll.is_none() => return None,
            _ => {}
        }
    } else if !crate::constfold::is_foldable(e) {
        return None;
    }
    match eval::eval_expr(e, &row, &ctx).ok()? {
        Value::Bool(b) => Some(b),
        Value::Null => Some(false),
        _ => None,
    }
}
