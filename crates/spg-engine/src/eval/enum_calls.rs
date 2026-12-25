//! The enum a call's value is of: the argument's for `coalesce`, `nullif`,
//! `greatest`, `least`, `max` and `min`, over a window too; and a bare
//! `(select m)` with no FROM of its own, which is the outer column it reads.

use alloc::string::String;
use spg_sql::ast::{Expr, SelectItem};
use spg_storage::ColumnSchema;

/// The argument or item whose user type the call `e` is of, and that type's
/// name, looked for once a level.
pub(super) fn arm<'e>(e: &'e Expr, columns: &'e [ColumnSchema]) -> Option<(&'e Expr, &'e str)> {
    let named = |a: &'e Expr| super::expr_enum_type_name(a, columns).map(|n| (a, n));
    if let Expr::ScalarSubquery(s) = e {
        return match (s.from.is_none(), s.items.as_slice()) {
            (true, [SelectItem::Expr { expr, .. }]) => named(expr),
            _ => None,
        };
    }
    let (Expr::FunctionCall { name, args, .. } | Expr::WindowFunction { name, args, .. }) = e
    else {
        return None;
    };
    let keeps = ["coalesce", "nullif", "greatest", "least", "max", "min"]
        .iter()
        .any(|n| name.eq_ignore_ascii_case(n));
    keeps.then(|| args.iter().find_map(named))?
}

/// The user type `e` is of when its arms decide it, from `key`, the type
/// the first arm with one gave: `coalesce`, `greatest`, `least` and a CASE
/// keep a domain over an enum only when every arm is of that domain, and
/// otherwise yield the enum, as PostgreSQL 18.6 resolves arms of different
/// types (a NULL or an untyped string among them, a CASE with no ELSE); a
/// bare `(select x)` is of what `x` is.
pub(crate) fn arms_type(
    e: &Expr,
    key: String,
    columns: &[ColumnSchema],
    cat: &spg_storage::Catalog,
) -> String {
    let arms: alloc::vec::Vec<&Expr> = match e {
        Expr::ScalarSubquery(s) => {
            return match (s.from.is_none(), s.items.as_slice()) {
                (true, [SelectItem::Expr { expr, .. }]) => {
                    super::user_type_key_of(expr, columns, cat).unwrap_or(key)
                }
                _ => key,
            };
        }
        Expr::FunctionCall { name, args, .. }
            if ["coalesce", "greatest", "least"]
                .iter()
                .any(|n| name.eq_ignore_ascii_case(n)) =>
        {
            args.iter().collect()
        }
        Expr::Case {
            branches,
            else_branch: Some(other),
            ..
        } => (branches.iter().map(|(_, t)| t))
            .chain([&**other])
            .collect(),
        Expr::Case { .. } => alloc::vec::Vec::new(),
        _ => return key,
    };
    let Some(base) = cat.domain_enum_base(&key) else {
        return key;
    };
    let kept = !arms.is_empty()
        && (arms.iter()).all(|a| super::user_type_key_of(a, columns, cat).as_ref() == Some(&key));
    if kept { key } else { String::from(base) }
}

/// The rank of `label` in the declaration order of the enum `expr` is of,
/// as an ORDER BY key; `None` when `expr` is of no enum or `label` is not
/// one of its labels.
pub(crate) fn rank(
    expr: &Expr,
    label: &str,
    columns: &[ColumnSchema],
    catalog: Option<&spg_storage::Catalog>,
) -> Option<spg_storage::Value<'static>> {
    let labels = super::expr_enum_labels(expr, columns, catalog)
        .or_else(|| subquery_labels(expr, catalog?))?;
    let ord = labels.iter().position(|l| l.as_str() == label)?;
    #[allow(clippy::cast_precision_loss)]
    Some(spg_storage::Value::Float(ord as f64))
}

/// The labels of the enum a scalar subquery over a FROM of its own answers
/// in, as its one output column is described.
fn subquery_labels<'c>(expr: &Expr, cat: &'c spg_storage::Catalog) -> Option<&'c [String]> {
    let Expr::ScalarSubquery(s) = expr else {
        return None;
    };
    let typing = crate::describe_sample::Typing::Static;
    let cols = crate::describe::describe_select_columns(s, cat, typing, &[], 0);
    let col = cols.first()?;
    let key = (col.user_enum_type.as_deref())
        .or_else(|| cat.domain_enum_base(col.user_domain_type.as_deref()?))?;
    cat.enum_types().get(key).map(|en| en.labels.as_slice())
}
