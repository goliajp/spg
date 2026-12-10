//! The constructs that give their parts a type, judged as PostgreSQL 18.6
//! analyses them, before any row: what AND, OR, NOT and CASE WHEN take is
//! boolean, the results of a CASE, the elements of an ARRAY, COALESCE's
//! arguments and an IN list share a type, and an untyped string among any
//! of them is read as that type.

use spg_sql::ast::{BinOp, Expr, Literal, UnOp};
use spg_storage::{Catalog, ColumnSchema, DataType};

use super::operators::read_as;
use crate::EngineError;
use crate::eval::{EvalContext, EvalError, unify_branch_types_static};

const BOOL: i64 = 16;

pub(super) fn check(e: &Expr, cols: &[ColumnSchema], cat: &Catalog) -> Result<(), EngineError> {
    let mut first = Ok(());
    crate::describe::walk_expr(e, &mut |n| {
        if first.is_ok() {
            first = node(n, cols, cat);
        }
    });
    first
}

fn node(e: &Expr, cols: &[ColumnSchema], cat: &Catalog) -> Result<(), EngineError> {
    let condition = |clause, e| boolean(clause, e, cols, cat);
    match e {
        Expr::Binary { lhs, op, rhs } if matches!(op, BinOp::And | BinOp::Or) => {
            let clause = if *op == BinOp::And { "AND" } else { "OR" };
            condition(clause, lhs)?;
            condition(clause, rhs)
        }
        Expr::Unary {
            op: UnOp::Not,
            expr,
        } => condition("NOT", expr),
        Expr::Case {
            operand,
            branches,
            else_branch,
        } => {
            for (when, _) in branches {
                match operand {
                    Some(o) => like(o, when, cols, cat)?,
                    None => condition("CASE/WHEN", when)?,
                }
            }
            let results = else_branch.as_deref().into_iter();
            let results = results.chain(branches.iter().map(|(_, r)| r));
            enum_literals(results.clone(), cols, cat)?;
            siblings("CASE", results, cols)
        }
        Expr::Array(items) => siblings("ARRAY", items.iter(), cols),
        Expr::InList { expr, list, .. } => {
            (list.iter()).try_for_each(|item| like(expr, item, cols, cat))
        }
        Expr::Binary { lhs, op, rhs } if comparison(*op) => {
            label(lhs, rhs, cols, cat)?;
            label(rhs, lhs, cols, cat)
        }
        Expr::FunctionCall { name, args, .. } => {
            let one_type = ["COALESCE", "GREATEST", "LEAST"]
                .into_iter()
                .find(|c| c.eq_ignore_ascii_case(name));
            match (one_type, &**args) {
                (Some(construct), _) => siblings(construct, args.iter(), cols),
                (None, [a, b]) if name.eq_ignore_ascii_case("nullif") => {
                    like(a, b, cols, cat)?;
                    like(b, a, cols, cat)
                }
                _ => Ok(()),
            }
        }
        Expr::Cast { expr, .. } => cast(e, expr, cols, cat),
        _ => Ok(()),
    }
}

/// A condition of `clause`: an untyped string is read as a boolean, and
/// anything else is one already.
pub(crate) fn boolean(
    clause: &'static str,
    e: &Expr,
    cols: &[ColumnSchema],
    cat: &Catalog,
) -> Result<(), EngineError> {
    let (ty, token) = match e {
        Expr::Literal(Literal::String(text)) => return read_as(text, BOOL),
        Expr::Literal(Literal::Null) => return Ok(()),
        Expr::Column(c) => (
            crate::describe::describe_expr_in(e, cols, Some(cat)),
            c.token,
        ),
        Expr::Literal(_) | Expr::Cast { .. } => (
            crate::describe::describe_expr_in(e, cols, Some(cat)),
            spg_sql::ast::SrcToken::NONE,
        ),
        _ => return Ok(()),
    };
    match ty.map(|s| s.ty) {
        None | Some(DataType::Bool) => Ok(()),
        Some(ty) => Err(EngineError::Eval(EvalError::NotBoolean {
            clause,
            type_name: crate::conversions::pg_type_name_for_error(ty),
            token,
        })),
    }
}

fn comparison(op: BinOp) -> bool {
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

/// An untyped string compared with an enum value is one of its labels,
/// whether the enum comes from a column, a cast, a call or a subquery.
fn label(with: &Expr, e: &Expr, cols: &[ColumnSchema], cat: &Catalog) -> Result<(), EngineError> {
    let Expr::Literal(Literal::String(text)) = e else {
        return Ok(());
    };
    let key = match with {
        Expr::Column(c) => crate::describe::columns::column(cols, c)
            .filter(|k| {
                k.user_domain_type.is_none() && crate::describe::array_element_type(k.ty).is_none()
            })
            .and_then(|k| cat.user_type_key(k.user_enum_type.as_deref()?)),
        _ => crate::eval::user_type_key_of(with, cols, cat).filter(|_| {
            crate::describe::describe_expr_in(with, cols, Some(cat))
                .is_none_or(|s| crate::describe::array_element_type(s.ty).is_none())
        }),
    };
    let Some(key) = key else {
        return Ok(());
    };
    match cat.enum_types().get(&key) {
        Some(t) if !t.labels.iter().any(|l| l == text) => {
            Err(EngineError::Eval(EvalError::TypeMismatch {
                detail: alloc::format!(
                    "invalid input value for enum {}: \"{text}\"",
                    crate::user_casts::shown(cat, &key)
                ),
            }))
        }
        _ => Ok(()),
    }
}

/// An untyped string compared with `with` is read as its type.
fn like(with: &Expr, e: &Expr, cols: &[ColumnSchema], cat: &Catalog) -> Result<(), EngineError> {
    label(with, e, cols, cat)?;
    let Expr::Literal(Literal::String(text)) = e else {
        return Ok(());
    };
    if !matches!(with, Expr::Column(_) | Expr::Cast { .. }) || made_here(with, cols) {
        return Ok(());
    }
    match crate::describe::describe_expr_in(with, cols, Some(cat)) {
        Some(s) => read_as(text, crate::system_catalog::pg_type_oid(s.ty)),
        None => Ok(()),
    }
}

/// Whether `e` reads a column of a type the catalog made, whose base type
/// is not how a string beside it is read.
pub(crate) fn made_here(e: &Expr, cols: &[ColumnSchema]) -> bool {
    let mut found = false;
    crate::describe::walk_expr(e, &mut |n| {
        if let Expr::Column(c) = n {
            found |= crate::describe::columns::column(cols, c).is_some_and(|k| {
                k.user_enum_type.is_some()
                    || k.user_domain_type.is_some()
                    || k.user_composite_type.is_some()
            });
        }
    });
    found
}

fn enum_literals<'e>(
    arms: impl Iterator<Item = &'e Expr> + Clone,
    cols: &[ColumnSchema],
    cat: &Catalog,
) -> Result<(), EngineError> {
    let Some((key, def)) = arms
        .clone()
        .filter_map(|arm| {
            let ty = crate::eval::expr_enum_type_name_pub(arm, cols)?;
            let scalar = crate::describe::describe_expr_in(arm, cols, Some(cat))
                .is_none_or(|shape| crate::describe::array_element_type(shape.ty).is_none());
            scalar.then(|| cat.user_type_key(ty)).flatten()
        })
        .find_map(|key| cat.enum_types().get(&key).map(|def| (key, def)))
    else {
        return Ok(());
    };
    let name = crate::user_casts::shown(cat, &key);
    for arm in arms {
        if let Expr::Literal(Literal::String(text)) = arm {
            let value = spg_storage::Value::Text(alloc::borrow::Cow::Borrowed(text));
            crate::eval::apply_enum_cast(value, def, &name)?;
        }
    }
    Ok(())
}

fn siblings<'e>(
    construct: &str,
    parts: impl Iterator<Item = &'e Expr> + Clone,
    cols: &[ColumnSchema],
) -> Result<(), EngineError> {
    if parts.clone().any(|p| made_here(p, cols)) {
        return Ok(());
    }
    let ctx = EvalContext::new(cols, None);
    unify_branch_types_static(construct, parts, &ctx).map_err(EngineError::Eval)
}

/// The scalar types whose casts among themselves `CASTS` lists in full.
const LISTED: [i64; 14] = [
    16, 17, 20, 21, 23, 700, 701, 1082, 1083, 1114, 1184, 1186, 1266, 1700,
];

/// A cast between two such types that has no conversion.
fn cast(e: &Expr, from: &Expr, cols: &[ColumnSchema], cat: &Catalog) -> Result<(), EngineError> {
    if !matches!(from, Expr::Column(_) | Expr::Cast { .. })
        || made_here(from, cols)
        || cat.user_casts().next().is_some()
    {
        return Ok(());
    }
    let ty = |e: &Expr| crate::describe::describe_expr_in(e, cols, Some(cat)).map(|s| s.ty);
    let (Some(a), Some(b)) = (ty(from), ty(e)) else {
        return Ok(());
    };
    let (x, y) = (
        crate::system_catalog::pg_type_oid(a),
        crate::system_catalog::pg_type_oid(b),
    );
    let listed = |t| LISTED.contains(&t);
    if x == y
        || !listed(x)
        || !listed(y)
        || (crate::casts::CASTS.iter()).any(|c| (c.0, c.1) == (x, y))
    {
        return Ok(());
    }
    let name = crate::conversions::pg_type_name_for_error;
    Err(EngineError::Eval(EvalError::TypeMismatch {
        detail: alloc::format!("cannot cast type {} to {}", name(a), name(b)),
    }))
}
