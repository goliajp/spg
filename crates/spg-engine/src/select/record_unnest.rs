//! `unnest` of an array of rows in FROM, as PostgreSQL 18.6 expands it: a
//! row type's elements give its fields as the item's columns, and an
//! anonymous record's need a column definition list.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{DataType, Row, Value};

use crate::EngineError;

/// Whether `names` are what an anonymous `ROW(…)` calls its fields.
fn anonymous(names: &[String]) -> bool {
    names
        .iter()
        .enumerate()
        .all(|(i, n)| *n == alloc::format!("f{}", i + 1))
}

fn raised(sqlstate: &'static str, message: String) -> EngineError {
    EngineError::Raised {
        sqlstate: sqlstate.into(),
        message,
    }
}

/// Refused where PostgreSQL refuses a column definition list: on a call
/// that does not return `record`, or beside WITH ORDINALITY.
pub(super) fn defs_refused(t: &spg_sql::ast::TableRef, value: &Value<'_>) -> Option<EngineError> {
    if t.column_defs.is_empty() {
        return None;
    }
    if t.with_ordinality {
        return Some(raised(
            "42601",
            String::from(
                "WITH ORDINALITY cannot be used with a column definition list\n\
                 HINT:  Put the column definition list inside ROWS FROM().",
            ),
        ));
    }
    (!matches!(value, Value::RecordArray(_))).then(|| {
        raised(
            "42601",
            String::from(
                "a column definition list is only allowed for functions returning \"record\"",
            ),
        )
    })
}

/// Refused before any row, where the call's type is known: a column
/// definition list beside WITH ORDINALITY, or on an array that is not one
/// of records.
pub(super) fn defs_refused_by_type(
    stmt: &spg_sql::ast::SelectStatement,
) -> Result<(), EngineError> {
    // a select list's call, which a FROM keeps where it is written
    let mut found = None;
    for item in &stmt.items {
        if let spg_sql::ast::SelectItem::Expr { expr, .. } = item {
            crate::describe::walk_expr(expr, &mut |n| match n {
                spg_sql::ast::Expr::FunctionCall { name, args, .. }
                    if found.is_none()
                        && name.eq_ignore_ascii_case("unnest")
                        && args.len() == 1 =>
                {
                    found = untyped(&args[0]);
                }
                spg_sql::ast::Expr::FieldAccess { base, field } if found.is_none() => {
                    // a field of a record no type names, one unnest or a subquery gives
                    found = crate::record_array::unnamed_field(base, field, |_| false)
                        .map(EngineError::Eval);
                }
                _ => {}
            });
        }
    }
    if let Some(refused) = found {
        return Err(refused);
    }
    let Some(from) = &stmt.from else {
        return Ok(());
    };
    for t in core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table)) {
        let Some(e) = t.unnest_expr.as_deref() else {
            continue;
        };
        if let Some(refused) = untyped(e) {
            return Err(refused);
        }
        // an array of records has no static type here; its value is judged when it is read
        let typed = crate::describe::describe_expr_type(e, &[]).map(|_| Value::Null);
        if let Some(refused) = typed.as_ref().and_then(|v| defs_refused(t, v)) {
            return Err(refused);
        }
        if t.with_ordinality
            && let Some(refused) = defs_refused(t, &Value::RecordArray(Vec::new()))
        {
            return Err(refused);
        }
    }
    Ok(())
}

/// An argument with no type yet, a bare NULL or string: `unnest` takes an
/// array, a tsvector or a multirange, and none is preferred (42725).
fn untyped(e: &spg_sql::ast::Expr) -> Option<EngineError> {
    use spg_sql::ast::{Expr, Literal};
    let unknown = |a: &Expr| matches!(a, Expr::Literal(Literal::Null | Literal::String(_)));
    let schema = match crate::select::unnest_zip_args(e) {
        Some(args) => args.iter().any(unknown).then_some("pg_catalog."),
        None => unknown(e).then_some(""),
    }?;
    Some(raised(
        "42725",
        alloc::format!(
            "function {schema}unnest(unknown) is not unique\n\
             HINT:  Could not choose a best candidate function. You might need to add explicit type casts."
        ),
    ))
}

/// The type a column definition names.
fn declared(target: &spg_sql::ast::CastTarget) -> Option<DataType> {
    let null = alloc::boxed::Box::new(spg_sql::ast::Expr::Literal(spg_sql::ast::Literal::Null));
    let cast = spg_sql::ast::Expr::Cast {
        expr: null,
        target: target.clone(),
    };
    crate::describe::describe_expr_type(&cast, &[])
}

/// The columns an `unnest` item of rows has, as a statement's description
/// reads them: its column definition list's, or the fields of the row type
/// its array holds.
pub(crate) fn columns(
    t: &spg_sql::ast::TableRef,
    cat: &spg_storage::Catalog,
) -> Option<Vec<spg_storage::ColumnSchema>> {
    use spg_storage::ColumnSchema;
    let expr = t.unnest_expr.as_deref()?;
    if !t.column_defs.is_empty() {
        let col = |(n, ty): &(String, spg_sql::ast::CastTarget)| {
            ColumnSchema::new(n.clone(), declared(ty).unwrap_or(DataType::Text), true)
        };
        return Some(t.column_defs.iter().map(col).collect());
    }
    use crate::column_type::anon_record::{Of, of};
    let (record, true) = of(Some(cat), expr, &[])? else {
        return None;
    };
    if t.with_ordinality {
        return None;
    }
    // a select list's unnest keeps each row whole, in one column
    if t.from_target_list {
        let name = t.unnest_column_aliases.first().unwrap_or(&t.name).clone();
        let mut whole = ColumnSchema::new(name, DataType::Text, true);
        match record {
            Of::Fields(f) => whole.record_fields = Some(f),
            Of::Type(key) => (whole.ty, whole.user_composite_type) = (DataType::Jsonb, Some(key)),
        }
        return Some(alloc::vec![whole]);
    }
    let Of::Type(key) = record else {
        return None;
    };
    let def = crate::plpgsql::row_types::composite_def(cat, &key)?;
    let field = |(i, (n, ty)): (usize, &(String, DataType))| {
        let mut c = ColumnSchema::new(n.clone(), *ty, true);
        c.user_composite_type = def.field_user_types.get(i).cloned().flatten();
        c
    };
    Some(def.fields.iter().enumerate().map(field).collect())
}

/// Whether a field of type `got` is what a definition of type `want`
/// takes: SPG holds every string type as text.
fn same_type(got: DataType, want: DataType) -> bool {
    let name = crate::conversions::pg_type_name_for_error;
    let text = |t| ["text", "character varying", "character", "name"].contains(&name(t).as_str());
    got == want || (text(got) && text(want))
}

/// The rows of `items` under the column definition list `defs`, refused
/// as PostgreSQL refuses a row that does not match it.
fn defined(
    items: &[Value<'static>],
    defs: &[(String, spg_sql::ast::CastTarget)],
) -> Result<(Vec<String>, Vec<DataType>, Vec<Row<'static>>), EngineError> {
    let names: Vec<String> = defs.iter().map(|(n, _)| n.clone()).collect();
    let types: Vec<DataType> = defs
        .iter()
        .map(|(_, t)| declared(t).unwrap_or(DataType::Text))
        .collect();
    let mismatch = |detail: String| {
        raised(
            "42804",
            alloc::format!(
                "function return row and query-specified return row do not match\nDETAIL:  {detail}"
            ),
        )
    };
    let mut rows = Vec::with_capacity(items.len());
    for v in items {
        let Value::Composite(fields) = v else {
            rows.push(Row::new(alloc::vec![Value::Null; defs.len()]));
            continue;
        };
        if fields.len() != defs.len() {
            return Err(mismatch(alloc::format!(
                "Returned row contains {} attributes, but query expects {}.",
                fields.len(),
                defs.len()
            )));
        }
        for (i, ((_, f), want)) in fields.iter().zip(&types).enumerate() {
            if let Some(got) = f.data_type().filter(|got| !same_type(*got, *want)) {
                return Err(mismatch(alloc::format!(
                    "Returned type {} at ordinal position {}, but query expects {}.",
                    crate::conversions::pg_type_name_for_error(got),
                    i + 1,
                    crate::conversions::pg_type_name_for_error(*want)
                )));
            }
        }
        rows.push(Row::new(cells(fields)));
    }
    Ok((names, types, rows))
}

/// The columns and rows of `items`, the elements of an array of rows: one
/// column per field, a NULL element a row of NULLs, or the column
/// definition list's when `defs` has one; `None` when they are not rows of
/// one shape.
pub(super) fn expand(
    items: &[Value<'static>],
    defs: &[(String, spg_sql::ast::CastTarget)],
) -> Option<Result<(Vec<String>, Vec<DataType>, Vec<Row<'static>>), EngineError>> {
    if !defs.is_empty() {
        return Some(defined(items, defs));
    }
    let names: Vec<String> = items.iter().find_map(|v| match v {
        Value::Composite(fields) => Some(fields.iter().map(|(n, _)| n.clone()).collect()),
        _ => None,
    })?;
    let same = |v: &Value<'static>| match v {
        Value::Composite(fields) => fields.iter().map(|(n, _)| n).eq(names.iter()),
        v => v.is_null(),
    };
    if !items.iter().all(same) {
        return None;
    }
    if anonymous(&names) {
        return Some(Err(EngineError::Raised {
            sqlstate: "42601".into(),
            message: String::from(
                "a column definition list is required for functions returning \"record\"",
            ),
        }));
    }
    let width = names.len();
    let field_type = |i: usize| {
        items.iter().find_map(|v| match v {
            Value::Composite(fields) => fields.get(i).and_then(|(_, f)| f.data_type()),
            _ => None,
        })
    };
    let types = (0..width)
        .map(|i| field_type(i).unwrap_or(DataType::Text))
        .collect();
    let rows: Vec<Row<'static>> = (items.iter())
        .map(|v| match v {
            Value::Composite(fields) => Row::new(cells(fields)),
            _ => Row::new(alloc::vec![Value::Null; width]),
        })
        .collect();
    Some(Ok((names, types, rows)))
}

/// A record's fields as a row's cells, each as it is once out of the record.
fn cells(fields: &[(String, Value<'static>)]) -> Vec<Value<'static>> {
    (fields.iter())
        .map(|(_, f)| crate::eval::record_tz::untag(f.clone()))
        .collect()
}
