//! The text-typed kinds (jsonpath, refcursor, the snapshots, aclitem and
//! the internals) carry text, which SPG would compare and sort; PostgreSQL
//! 18.6 has no operator for them but aclitem's `=`, so it refuses a
//! comparison, an ORDER BY, and a GROUP BY or DISTINCT before any row.

use spg_sql::ast::{BinOp, Expr, Literal};
use spg_storage::{ColumnSchema, DataType, TextKind};

use crate::EngineError;
use crate::eval::EvalError;

fn kind_of(e: &Expr, cols: &[ColumnSchema]) -> Option<TextKind> {
    match super::typed(e, cols)? {
        DataType::TextTyped(kind) => Some(kind),
        _ => None,
    }
}

fn refused(detail: alloc::string::String) -> EngineError {
    EngineError::Eval(EvalError::TypeMismatch { detail })
}

/// A refusal of the key `key`, under the column it is.
fn at_key(e: EngineError, key: &Expr) -> EngineError {
    match key {
        Expr::Column(c) if let Some(from) = c.token.index() => EngineError::Located {
            at: spg_sql::element_position::Element::Word {
                from,
                word: c.name.clone(),
                nth: 0,
            },
            inner: alloc::boxed::Box::new(e),
        },
        _ => e,
    }
}

/// A comparison with a text-typed operand.
pub(super) fn comparison(
    lhs: &Expr,
    op: BinOp,
    rhs: &Expr,
    cols: &[ColumnSchema],
) -> Result<(), EngineError> {
    let (l, r) = (kind_of(lhs, cols), kind_of(rhs, cols));
    if l.is_none() && r.is_none() {
        return Ok(());
    }
    let name = |e: &Expr, k: Option<TextKind>| match (k, e) {
        (Some(k), _) => k.type_name(),
        (None, Expr::Literal(Literal::String(_))) => "unknown",
        (None, e) => super::typed(e, cols)
            .and_then(crate::eval::pg_typeof_name_for_datatype)
            .unwrap_or("unknown"),
    };
    let (ln, rn) = (name(lhs, l), name(rhs, r));
    let spelled = match op {
        BinOp::Eq | BinOp::IsDistinctFrom | BinOp::IsNotDistinctFrom => "=",
        BinOp::NotEq => "<>",
        BinOp::Lt => "<",
        BinOp::LtEq => "<=",
        BinOp::Gt => ">",
        BinOp::GtEq => ">=",
        _ => return Ok(()),
    };
    // aclitem has `=`, and an untyped literal beside it is read as one
    if spelled == "="
        && matches!(
            (ln, rn),
            ("aclitem", "aclitem" | "unknown") | ("unknown", "aclitem")
        )
    {
        return Ok(());
    }
    Err(refused(alloc::format!(
        "operator does not exist: {ln} {spelled} {rn}\nHINT:  No operator matches the given \
         name and argument types. You might need to add explicit type casts."
    )))
}

/// The type of `e` when it is one PostgreSQL has no equality for: a
/// text-typed kind, json, xml, a geometric type (whose `=`, where it has
/// one, compares a measure); `ordering` adds cid and xid, which have `=`.
fn without(e: &Expr, cols: &[ColumnSchema], ordering: bool) -> Option<&'static str> {
    match super::typed(e, cols)? {
        DataType::TextTyped(kind) => Some(kind.type_name()),
        DataType::Json => Some("json"),
        DataType::Xml => Some("xml"),
        t @ (DataType::Point
        | DataType::Lseg
        | DataType::Path
        | DataType::PgBox
        | DataType::Polygon
        | DataType::Line
        | DataType::Circle) => crate::eval::pg_typeof_name_for_datatype(t),
        t @ (DataType::Cid | DataType::Xid) if ordering => {
            crate::eval::pg_typeof_name_for_datatype(t)
        }
        _ => None,
    }
}

fn unordered(e: &Expr, cols: &[ColumnSchema]) -> Option<&'static str> {
    without(e, cols, true)
}

/// An ORDER BY key of a type with no ordering.
pub(super) fn order_key(e: &Expr, cols: &[ColumnSchema]) -> Result<(), EngineError> {
    match unordered(e, cols) {
        Some(name) => Err(at_key(
            refused(alloc::format!(
                "could not identify an ordering operator for type {name}\nHINT:  Use an \
                 explicit ordering operator or modify the query."
            )),
            e,
        )),
        None => Ok(()),
    }
}

/// A key PostgreSQL sorts to group by of a type with equality but no
/// ordering: an aggregate's DISTINCT argument, a window's PARTITION BY.
fn sortable(e: &Expr, cols: &[ColumnSchema], partition: bool) -> Result<(), EngineError> {
    let Some(name) = unordered(e, cols) else {
        return Ok(());
    };
    Err(at_key(
        if partition {
            EngineError::Unsupported(
                "could not implement window PARTITION BY\nDETAIL:  Window partitioning \
                 columns must be of sortable datatypes."
                    .into(),
            )
        } else {
            refused(alloc::format!(
                "could not identify an ordering operator for type {name}\nDETAIL:  \
                 Aggregates with DISTINCT must be able to sort their inputs."
            ))
        },
        e,
    ))
}

/// A GROUP BY or DISTINCT key of a type with no equality: aclitem has one.
pub(super) fn equality_key(e: &Expr, cols: &[ColumnSchema]) -> Result<(), EngineError> {
    match without(e, cols, false) {
        Some(name) if name != TextKind::AclItem.type_name() => Err(at_key(
            refused(alloc::format!(
                "could not identify an equality operator for type {name}"
            )),
            e,
        )),
        _ => Ok(()),
    }
}

/// The keys inside `e`: an aggregate's DISTINCT arguments and ORDER BY,
/// a window's PARTITION BY and ORDER BY.
pub(super) fn inner_keys(e: &Expr, cols: &[ColumnSchema]) -> Result<(), EngineError> {
    let mut found = Ok(());
    let _: Result<(), ()> = e.clone().for_each_node_mut(
        &mut |n| {
            let r = match n {
                Expr::AggregateOrdered {
                    call,
                    order_by,
                    distinct,
                    ..
                } => {
                    let args = match call.as_ref() {
                        Expr::FunctionCall { args, .. } if *distinct => args.as_slice(),
                        _ => &[],
                    };
                    (args.iter().try_for_each(|a| equality_key(a, cols)))
                        .and_then(|()| args.iter().try_for_each(|a| sortable(a, cols, false)))
                        .and_then(|()| order_by.iter().try_for_each(|o| order_key(&o.expr, cols)))
                }
                Expr::WindowFunction {
                    partition_by,
                    order_by,
                    ..
                } => (order_by.iter())
                    .try_for_each(|o| order_key(&o.0, cols))
                    .and_then(|()| partition_by.iter().try_for_each(|p| equality_key(p, cols)))
                    .and_then(|()| {
                        partition_by
                            .iter()
                            .try_for_each(|p| sortable(p, cols, true))
                    }),
                _ => Ok(()),
            };
            if found.is_ok() {
                found = r;
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
    found
}

/// An error about the operator of `<lhs> op <rhs>`, located at that operator:
/// the last one written before the first column `rhs` names, which tells it
/// from the same operator elsewhere in the statement (`a || ':' || b`).
pub(super) fn at_operator(e: EngineError, rhs: &Expr) -> EngineError {
    let (_, msg) = crate::sqlstate::error_to_wire(&e);
    let Some(op) = msg
        .strip_prefix("operator does not exist: ")
        .or_else(|| msg.strip_prefix("operator is not unique: "))
        .and_then(|r| r.lines().next())
        .and_then(|r| {
            r.split(' ')
                .find(|w| !w.is_empty() && w.chars().all(|c| "+-*/<>=~!@#%^&|`?".contains(c)))
        })
        .map(alloc::string::String::from)
    else {
        return e;
    };
    let mut first = None;
    let mut on_col = |c: &spg_sql::ast::ColumnName| first = first.or(c.token.index());
    crate::expr_analysis::visit_expr_columns_and_subqueries(rhs, &mut on_col, &mut |_| {});
    let Some(before) = first else {
        return e;
    };
    EngineError::Located {
        at: spg_sql::element_position::Element::OperatorBefore { before, op },
        inner: alloc::boxed::Box::new(e),
    }
}

/// Every sort and grouping key of `stmt`, the ones inside its expressions
/// among them.
pub(super) fn keys(
    stmt: &spg_sql::ast::SelectStatement,
    cols: &[ColumnSchema],
) -> Result<(), EngineError> {
    use spg_sql::ast::SelectItem;
    for o in &stmt.order_by {
        order_key(&o.expr, cols)?;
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
        equality_key(e, cols)?;
    }
    let exprs = stmt.items.iter().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    for e in exprs
        .chain(&stmt.having)
        .chain(stmt.order_by.iter().map(|o| &o.expr))
    {
        inner_keys(e, cols)?;
    }
    Ok(())
}
