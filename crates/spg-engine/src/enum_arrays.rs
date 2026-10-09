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
/// the enum (or of a domain over it), or a cast to `enum[]`.
pub(crate) fn array_labels<'c>(e: &Expr, ctx: &EvalContext<'c>) -> Option<&'c [String]> {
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
        _ => return None,
    };
    let base = cat.domain_enum_base(&name).unwrap_or(&name);
    cat.enum_types().get(base).map(|en| en.labels.as_slice())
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
    let labels = array_labels(lhs, ctx).or_else(|| array_labels(rhs, ctx))?;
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
