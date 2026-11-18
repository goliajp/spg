//! Arrays of an enum compare and sort by the enum's declaration order,
//! element by element, as PostgreSQL 18.6 does: `ARRAY['ok']::mood[] <
//! ARRAY['happy']::mood[]` when `ok` is declared before `happy`, whatever
//! their spelling.

use alloc::string::String;
use alloc::vec::Vec;
use core::cmp::Ordering;

use spg_sql::ast::{BinOp, CastTarget, Expr};
use spg_storage::Value;

use crate::eval::{EvalContext, EvalError};

/// The labels of the enum an array expression holds: an array column of
/// the enum (or of a domain over it), a cast to `enum[]`, or an ARRAY of
/// the enum's values.
pub(crate) fn array_labels<'c>(e: &Expr, ctx: &EvalContext<'c>) -> Option<&'c [String]> {
    array_enum(e, ctx).map(|(_, labels)| labels)
}

/// The enum an array expression holds, by its stored key, with its labels.
fn array_enum<'c>(e: &Expr, ctx: &EvalContext<'c>) -> Option<(String, &'c [String])> {
    let cat = ctx.catalog?;
    let name = match e {
        Expr::Cast {
            target: CastTarget::Named(n),
            ..
        } => match crate::user_type_arrays::resolve_type_name(cat, n)? {
            (key, true) => key,
            (_, false) => return None,
        },
        Expr::Column(c) => {
            let col = ctx.columns.get(crate::eval::find_column_pos(c, ctx)?)?;
            crate::conversions::array_element_type(col.ty)?;
            String::from(
                col.user_enum_type
                    .as_deref()
                    .or(col.user_domain_type.as_deref())?,
            )
        }
        Expr::Array(items) => return items.iter().find_map(|i| scalar_enum(i, ctx)),
        _ => return None,
    };
    labelled(name, ctx)
}

/// The enum a scalar expression is of, by its stored key, with its labels.
fn scalar_enum<'c>(e: &Expr, ctx: &EvalContext<'c>) -> Option<(String, &'c [String])> {
    labelled(
        crate::eval::user_type_key_of(e, ctx.columns, ctx.catalog?)?,
        ctx,
    )
}

fn labelled<'c>(name: String, ctx: &EvalContext<'c>) -> Option<(String, &'c [String])> {
    let cat = ctx.catalog?;
    let base = String::from(cat.domain_enum_base(&name).unwrap_or(&name));
    let labels = cat.enum_types().get(&base)?.labels.as_slice();
    Some((base, labels))
}

/// An untyped string literal beside a value of the enum is read as one
/// (an array literal beside an array of it), so a label the enum does not
/// have is refused, as PostgreSQL refuses it.
fn untyped_are_labels<'e>(
    exprs: impl IntoIterator<Item = &'e Expr>,
    (name, labels): (&str, &[String]),
    array: bool,
) -> Result<(), EvalError> {
    for e in exprs {
        let Expr::Literal(spg_sql::ast::Literal::String(s)) = e else {
            continue;
        };
        let items = if array {
            crate::conversions::decode_text_array_literal(s).unwrap_or_default()
        } else {
            alloc::vec![Some(s.clone())]
        };
        if let Some(bad) = items.into_iter().flatten().find(|i| !labels.contains(i)) {
            return Err(EvalError::TypeMismatch {
                detail: alloc::format!(
                    "invalid input value for enum {}: \"{bad}\"",
                    spg_sql::namespace::display_key(name)
                ),
            });
        }
    }
    Ok(())
}

/// Each element's position in `labels` (NULL stays NULL); `None` when an
/// element is not one of them.
fn ranks(labels: &[String], items: &[Option<String>]) -> Option<Vec<Option<usize>>> {
    items
        .iter()
        .map(|o| match o {
            None => Some(None),
            Some(s) => labels.iter().position(|l| l == s).map(Some),
        })
        .collect()
}

/// An enum array as the key ORDER BY sorts it by: its elements' positions.
pub(crate) fn order_value(labels: &[String], v: &Value<'_>) -> Option<Value<'static>> {
    let Value::TextArray(items) = v else {
        return None;
    };
    #[allow(clippy::cast_precision_loss)]
    let keys = ranks(labels, items)?
        .into_iter()
        .map(|r| r.map(|p| p as f64))
        .collect();
    Some(Value::FloatArray(keys))
}

/// `a < b` and the other comparisons between two arrays of one enum (a
/// string literal on either side read as an array of it): element by
/// element by position, NULL after every label, then the shorter first.
pub(crate) fn compare(
    op: BinOp,
    lhs: &Expr,
    rhs: &Expr,
    l: &Value<'_>,
    r: &Value<'_>,
    ctx: &EvalContext<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    if !matches!(
        op,
        BinOp::Eq | BinOp::NotEq | BinOp::Lt | BinOp::LtEq | BinOp::Gt | BinOp::GtEq
    ) {
        return None;
    }
    let (name, labels) = array_enum(lhs, ctx).or_else(|| array_enum(rhs, ctx))?;
    if let Err(e) = untyped_are_labels([lhs, rhs], (&name, labels), true) {
        return Some(Err(e));
    }
    let ord = cmp(labels, l, r)?;
    let answer = match op {
        BinOp::Eq => ord == Ordering::Equal,
        BinOp::NotEq => ord != Ordering::Equal,
        BinOp::Lt => ord == Ordering::Less,
        BinOp::LtEq => ord != Ordering::Greater,
        BinOp::Gt => ord == Ordering::Greater,
        _ => ord != Ordering::Less,
    };
    Some(Ok(Value::Bool(answer)))
}

/// Two arrays of one enum by position, element by element, NULL after
/// every label, then the shorter first; a string is read as an array
/// literal. `None` when either is not such an array.
pub(crate) fn cmp(labels: &[String], l: &Value<'_>, r: &Value<'_>) -> Option<Ordering> {
    let items = |v: &Value<'_>| match v {
        Value::TextArray(items) => Some(items.clone()),
        Value::Text(s) => crate::conversions::decode_text_array_literal(s).ok(),
        _ => None,
    };
    let (a, b) = (ranks(labels, &items(l)?)?, ranks(labels, &items(r)?)?);
    let elem = |x: &Option<usize>, y: &Option<usize>| match (x, y) {
        (Some(x), Some(y)) => x.cmp(y),
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
    };
    Some(
        a.iter()
            .zip(&b)
            .map(|(x, y)| elem(x, y))
            .find(|o| *o != Ordering::Equal)
            .unwrap_or_else(|| a.len().cmp(&b.len())),
    )
}

/// `greatest` or `least` over an enum, or arrays of one, by position;
/// `None` when no argument is of an enum or a value is not one of its
/// labels.
pub(crate) fn greatest_least(
    greatest: bool,
    args: &[Expr],
    vals: &[Value<'static>],
    ctx: &EvalContext<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    let array = args.iter().find_map(|a| array_enum(a, ctx));
    let is_array = array.is_some();
    let (name, labels) = match array {
        Some(found) => found,
        None => args.iter().find_map(|a| scalar_enum(a, ctx))?,
    };
    if let Err(e) = untyped_are_labels(args, (&name, labels), is_array) {
        return Some(Err(e));
    }
    let mut best: Option<&Value<'static>> = None;
    for v in vals.iter().filter(|v| !v.is_null()) {
        best = Some(match best {
            None => v,
            Some(b) => match crate::eval::enum_ord_cmp(labels, v, b)? {
                Ordering::Greater if greatest => v,
                Ordering::Less if !greatest => v,
                _ => b,
            },
        });
    }
    Some(Ok(best.cloned().unwrap_or(Value::Null)))
}

/// `ARRAY['zzz', 'ok'::mood]`: an untyped element beside a value of an
/// enum is read as one, so a label the enum does not have is refused.
pub(crate) fn untyped_in_array(items: &[Expr], ctx: &EvalContext<'_>) -> Result<(), EvalError> {
    let untyped = |e: &Expr| matches!(e, Expr::Literal(spg_sql::ast::Literal::String(_)));
    if !items.iter().any(untyped) {
        return Ok(());
    }
    match items.iter().find_map(|i| scalar_enum(i, ctx)) {
        Some((name, labels)) => untyped_are_labels(items, (&name, labels), false),
        None => Ok(()),
    }
}
