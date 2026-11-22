//! An array of anonymous records, as `ARRAY[ROW(1, 'x'), ROW(2, 'y')]`
//! builds it: PostgreSQL 18.6's `record[]`, whose elements keep their
//! fields and field types, so `(arr[1]).f1` is the integer it was. SPG built
//! a `text[]` of the records' text.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::Value;

/// The array `ARRAY[…]` builds when it holds records: every element a
/// record or NULL, one at least a record.
pub(crate) fn of(items: &[Value<'static>]) -> Option<Value<'static>> {
    let records = items
        .iter()
        .all(|v| matches!(v, Value::Composite(_) | Value::Null))
        && items.iter().any(|v| matches!(v, Value::Composite(_)));
    records.then(|| Value::RecordArray(items.to_vec()))
}

/// Its text: each record's text as an array element, `{"(1,x)","(2,y)"}`.
pub(crate) fn text(items: &[Value<'static>]) -> String {
    let texts: Vec<Option<String>> = items
        .iter()
        .map(|v| (!v.is_null()).then(|| crate::eval::value_to_text(v)))
        .collect();
    crate::eval::format_text_array(&texts)
}

/// The rows of `ARRAY[ROW(…), …]` written with no type: every element a `ROW(…)` or NULL, one
/// at least a `ROW(…)`. Its records' fields have no names a query can select, and an untyped
/// string among them stays `unknown`, which has no equality.
fn anonymous_rows(e: &spg_sql::ast::Expr) -> Option<Vec<&[spg_sql::ast::Expr]>> {
    use spg_sql::ast::{Expr, Literal};
    let Expr::Array(items) = e else {
        return None;
    };
    let rows: Vec<&[Expr]> = (items.iter())
        .filter_map(|i| match i {
            Expr::FunctionCall { name, args, .. } if name.eq_ignore_ascii_case("row") => {
                Some(args.as_slice())
            }
            _ => None,
        })
        .collect();
    let rest_null = (items.iter())
        .filter(
            |i| !matches!(i, Expr::FunctionCall { name, .. } if name.eq_ignore_ascii_case("row")),
        )
        .all(|i| matches!(i, Expr::Literal(Literal::Null)));
    (!rows.is_empty() && rest_null).then_some(rows)
}

/// `(ARRAY[ROW(…)])[i].f`, or a column `anonymous` says holds such an array: PostgreSQL 18.6
/// cannot name a field of such an element.
pub(crate) fn unnamed_field(
    base: &spg_sql::ast::Expr,
    field: &str,
    anonymous: impl FnOnce(&spg_sql::ast::Expr) -> bool,
) -> Option<crate::eval::EvalError> {
    let spg_sql::ast::Expr::ArraySubscript { target, .. } = base else {
        return None;
    };
    let column = matches!(**target, spg_sql::ast::Expr::Column(_));
    if anonymous_rows(target).is_none() && !(column && anonymous(target)) {
        return None;
    }
    Some(crate::eval::EvalError::TypeMismatch {
        detail: alloc::format!("could not identify column \"{field}\" in record data type"),
    })
}

/// `=` between two such arrays whose records both hold an untyped string in one column. Both
/// are constants, which PostgreSQL compares while planning, before a row is read.
pub(crate) fn refuse_unknown_equality(
    op: spg_sql::ast::BinOp,
    lhs: &spg_sql::ast::Expr,
    rhs: &spg_sql::ast::Expr,
) -> Result<(), crate::eval::EvalError> {
    use spg_sql::ast::BinOp;
    if !matches!(
        op,
        BinOp::Eq | BinOp::NotEq | BinOp::IsDistinctFrom | BinOp::IsNotDistinctFrom
    ) {
        return Ok(());
    }
    // an untyped string and a NULL in a ROW are both `unknown`
    let untyped = |e: &spg_sql::ast::Expr| {
        crate::eval::is_unknown_string_literal(e)
            || matches!(e, spg_sql::ast::Expr::Literal(spg_sql::ast::Literal::Null))
    };
    let unknown_at = |rows: &[&[spg_sql::ast::Expr]]| -> Vec<usize> {
        (rows.iter())
            .flat_map(|r| r.iter().enumerate())
            .filter(|(_, e)| untyped(e))
            .map(|(i, _)| i)
            .collect()
    };
    let (Some(l), Some(r)) = (anonymous_rows(lhs), anonymous_rows(rhs)) else {
        return Ok(());
    };
    let (first_l, first_r) = (l[0], r[0]);
    let (l, r) = (unknown_at(&l), unknown_at(&r));
    if l.iter().any(|i| r.contains(i)) {
        return Err(crate::eval::EvalError::Raised {
            sqlstate: "42883".into(),
            message: String::from("could not identify an equality operator for type unknown"),
        });
    }
    // the first records' fields, compared column by column, must be of one type
    let type_of = |e: &spg_sql::ast::Expr| {
        if untyped(e) {
            return Some(String::from("unknown"));
        }
        crate::describe::describe_expr_type(e, &[]).map(crate::conversions::pg_type_name_for_error)
    };
    for (i, (a, b)) in first_l.iter().zip(first_r).enumerate() {
        if let (Some(ta), Some(tb)) = (type_of(a), type_of(b))
            && ta != tb
        {
            return Err(crate::eval::EvalError::Raised {
                sqlstate: "42804".into(),
                message: alloc::format!(
                    "cannot compare dissimilar column types {ta} and {tb} at record column {}",
                    i + 1
                ),
            });
        }
    }
    Ok(())
}
