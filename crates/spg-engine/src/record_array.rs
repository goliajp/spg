//! An array of anonymous records, as `ARRAY[ROW(1, 'x'), ROW(2, 'y')]`
//! builds it: PostgreSQL 18.6's `record[]`, whose elements keep their
//! fields and field types, so `(arr[1]).f1` is the integer it was. SPG built
//! a `text[]` of the records' text.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::Value;

pub(crate) mod source;

/// The array `ARRAY[…]` builds when it holds records: every element a
/// record or NULL, one at least a record or cast to `record`.
pub(crate) fn of(
    written: &[spg_sql::ast::Expr],
    items: &[Value<'static>],
) -> Option<Value<'static>> {
    let records = items
        .iter()
        .all(|v| matches!(v, Value::Composite(_) | Value::Null))
        && (items.iter().any(|v| matches!(v, Value::Composite(_)))
            || written.iter().any(null_record));
    records.then(|| Value::RecordArray(items.to_vec()))
}

/// `expr::record`.
pub(crate) fn null_record(e: &spg_sql::ast::Expr) -> bool {
    use spg_sql::ast::{CastTarget, Expr};
    matches!(e, Expr::Cast { target: CastTarget::Named(n), .. } if n.eq_ignore_ascii_case("record"))
}

/// An array of a composite type or a relation's rows, kept as its records'
/// text, as records of that type.
pub(crate) fn of_type(
    items: Vec<Option<String>>,
    def: &spg_storage::CompositeDef,
    cat: &spg_storage::Catalog,
) -> Result<Value<'static>, crate::eval::EvalError> {
    let record = |item: Option<String>| match item {
        None => Ok(Value::Null),
        Some(t) => crate::eval::apply_composite_cast_pub(Value::text(t), def, Some(cat)),
    };
    let records = items.into_iter().map(record).collect::<Result<_, _>>()?;
    Ok(Value::RecordArray(records))
}

/// An array given to a column of a composite type's array, or cast to the
/// array type, its records of the type: as they are when `as_stored` says
/// the array already is one of the type, else each record and each
/// record's text fitted to the type's fields as an assignment.
pub(crate) fn assigned_of_type(
    v: Value<'static>,
    def: &spg_storage::CompositeDef,
    cat: &spg_storage::Catalog,
    as_stored: bool,
) -> Result<Value<'static>, crate::eval::EvalError> {
    let items = match v {
        Value::RecordArray(items) => items,
        Value::Text(_) | Value::TextArray(_) => {
            let texts =
                crate::conversions::coerce_value(v, spg_storage::DataType::TextArray, "", 0)
                    .map_err(|e| crate::eval::EvalError::TypeMismatch {
                        detail: alloc::format!("{e}"),
                    })?;
            let Value::TextArray(items) = texts else {
                return Ok(texts);
            };
            if as_stored {
                return stored_of_type(items, def, cat);
            }
            return of_type(items, def, cat);
        }
        other => return Ok(other),
    };
    let record = |item: Value<'static>| match item {
        Value::Null => Ok(Value::Null),
        v if as_stored => crate::eval::read_stored_composite(v, def, Some(cat)),
        v => crate::eval::apply_composite_cast_pub(v, def, Some(cat)),
    };
    let records = items.into_iter().map(record).collect::<Result<_, _>>()?;
    Ok(Value::RecordArray(records))
}

/// A query's answer `v` from column `col`, an array of a row type as its
/// records of the type, which its text alone does not say they are.
pub(crate) fn answered(
    v: Value<'static>,
    col: Option<&spg_storage::ColumnSchema>,
    cat: &spg_storage::Catalog,
) -> Result<Value<'static>, crate::eval::EvalError> {
    let key = col
        .filter(|c| c.ty == spg_storage::DataType::TextArray && c.user_domain_type.is_none())
        .and_then(|c| c.user_composite_type.as_deref());
    let def = key.and_then(|k| crate::plpgsql::row_types::composite_def(cat, k));
    match (v, def) {
        (Value::TextArray(items), Some(def)) => stored_of_type(items, &def, cat),
        (v, _) => Ok(v),
    }
}

/// `v` from column `col` as the literal an `INSERT … SELECT` inserts: a
/// record of a row type, or an array of them, read back as stored, so it
/// stays the type's and is not fitted again. A column's type also keeps an
/// instant its zone.
pub(crate) fn answered_literal(
    v: Value<'static>,
    col: Option<&spg_storage::ColumnSchema>,
    cat: &spg_storage::Catalog,
) -> Result<spg_sql::ast::Expr, crate::EngineError> {
    let v = answered(v, col, cat)?;
    // the column's row type, an array of it for an array of records
    let key = match (&v, col.and_then(|c| c.user_composite_type.as_deref())) {
        _ if col.is_some_and(|c| c.user_domain_type.is_some()) => None,
        (Value::Composite(_), Some(k)) => Some(String::from(k)),
        (Value::RecordArray(_), Some(k)) => Some(alloc::format!("{k}[]")),
        _ => None,
    };
    match key {
        Some(k)
            if crate::plpgsql::row_types::composite_def(cat, k.trim_end_matches("[]"))
                .is_some() =>
        {
            Ok(source::stored(record_literal(v)?, &k))
        }
        // a derived table's or a VALUES list's row
        Some(_) if matches!(v, Value::Composite(_)) => Ok(source::anonymous(record_literal(v)?)),
        _ => crate::substitute::value_to_literal_expr_permissive_typed(v, col.map(|c| c.ty)),
    }
}

/// A record, or an array of records, as the literal that rebuilds it; any
/// other value as its own literal.
pub(crate) fn record_literal(v: Value<'static>) -> Result<spg_sql::ast::Expr, crate::EngineError> {
    use spg_sql::ast::{Expr, Literal};
    let record = |v: Value<'static>| match v {
        Value::Composite(fields) => crate::record_compare::rebuilt(fields),
        Value::Null => Ok(Expr::Literal(Literal::Null)),
        v => crate::substitute::value_to_literal_expr(v),
    };
    match v {
        Value::RecordArray(items) => {
            let items = items.into_iter().map(record).collect::<Result<_, _>>()?;
            Ok(Expr::Array(items))
        }
        v => record(v),
    }
}

/// A stored array of a composite type or a relation's rows, read back as
/// records of that type without fitting them to its fields' modifiers.
pub(crate) fn stored_of_type(
    items: Vec<Option<String>>,
    def: &spg_storage::CompositeDef,
    cat: &spg_storage::Catalog,
) -> Result<Value<'static>, crate::eval::EvalError> {
    let record = |item: Option<String>| match item {
        None => Ok(Value::Null),
        Some(t) => crate::eval::read_stored_composite(Value::text(t), def, Some(cat)),
    };
    let records = items.into_iter().map(record).collect::<Result<_, _>>()?;
    Ok(Value::RecordArray(records))
}

/// Text beside the array `model`, read as an array of its records' type;
/// anonymous records have no type to read text as.
pub(crate) fn of_text(
    text: &str,
    model: &[Value<'static>],
) -> Result<Value<'static>, crate::eval::EvalError> {
    let refused = |detail: &str| crate::eval::EvalError::TypeMismatch {
        detail: detail.into(),
    };
    let fields = model.iter().find_map(|v| match v {
        Value::Composite(f) => Some(f),
        _ => None,
    });
    if text.trim() == "{}" {
        return Ok(Value::RecordArray(Vec::new()));
    }
    let read = crate::conversions::coerce_value(
        Value::text(String::from(text)),
        spg_storage::DataType::TextArray,
        "",
        0,
    );
    // the array is read before its elements' type is looked at
    let Ok(Value::TextArray(items)) = read else {
        return Err(refused(&crate::conversions::malformed_array_literal(text)));
    };
    if fields.is_some_and(|f| f.first().is_some_and(|(n, _)| n == "f1")) {
        return Err(crate::eval::EvalError::Raised {
            sqlstate: "0A000".into(),
            message: "input of anonymous composite types is not implemented".into(),
        });
    }
    let record = |t: String| {
        let model = fields.map_or(&[][..], Vec::as_slice);
        let parsed = crate::eval::parse_record_text(&t);
        let why = match &parsed {
            _ if !t.trim_start().starts_with('(') => Some("Missing left parenthesis."),
            None => Some("Unexpected end of input."),
            Some(c) if !model.is_empty() && c.len() > model.len() => Some("Too many columns."),
            Some(c) if !model.is_empty() && c.len() < model.len() => Some("Too few columns."),
            Some(_) => None,
        };
        let (Some(parsed), None) = (parsed, why) else {
            let why = why.unwrap_or_default();
            return Err(refused(&alloc::format!(
                "malformed record literal: \"{t}\"\nDETAIL:  {why}"
            )));
        };
        let field = |(i, v): (usize, Option<String>)| {
            let (name, like) = model
                .get(i)
                .map_or((String::new(), None), |(n, m)| (n.clone(), m.data_type()));
            let v = v.map_or(Value::Null, Value::text);
            let v = match like {
                Some(ty) => crate::conversions::coerce_value(v, ty, "", 0)
                    .map_err(crate::plpgsql::errors::engine_to_eval)?,
                None => v,
            };
            Ok((name, v))
        };
        let fields = parsed.into_iter().enumerate().map(field);
        Ok(Value::Composite(fields.collect::<Result<_, _>>()?))
    };
    let items = items.into_iter().map(|t| t.map_or(Ok(Value::Null), record));
    Ok(Value::RecordArray(items.collect::<Result<_, _>>()?))
}

/// Each record's text.
pub(crate) fn texts(items: &[Value<'static>]) -> Vec<Option<String>> {
    (items.iter())
        .map(|v| (!v.is_null()).then(|| crate::eval::value_to_text(v)))
        .collect()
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
    use spg_sql::ast::{Expr, SelectItem};
    let target = match base {
        Expr::ArraySubscript { target, .. } => &**target,
        // an element unnest gives
        Expr::FunctionCall { name, args, .. } if name.eq_ignore_ascii_case("unnest") => {
            match args.as_slice() {
                [a] => a,
                _ => return None,
            }
        }
        // `(SELECT ROW(…))`, a row of no named type
        Expr::ScalarSubquery(q) if !crate::subquery::array_literal::is_array_subquery(q) => {
            let [
                SelectItem::Expr {
                    expr: Expr::FunctionCall { name, .. },
                    ..
                },
            ] = q.items.as_slice()
            else {
                return None;
            };
            return name
                .eq_ignore_ascii_case("row")
                .then(|| unidentified(field));
        }
        _ => return None,
    };
    let column = matches!(*target, Expr::Column(_));
    if anonymous_rows(target).is_none() && !(column && anonymous(target)) {
        return None;
    }
    Some(unidentified(field))
}

fn unidentified(field: &str) -> crate::eval::EvalError {
    crate::eval::EvalError::TypeMismatch {
        detail: alloc::format!("could not identify column \"{field}\" in record data type"),
    }
}
