//! Several-array `unnest(a, b, …)` in FROM, as PostgreSQL 18.6 zips it:
//! the arrays read in parallel, a shorter one padded with NULLs, an array
//! of a row type giving that type's fields as columns, every other array
//! one column named `unnest`.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::{Catalog, ColumnSchema, DataType, Row, Value};

use crate::EngineError;
use crate::eval::{self, EvalContext};

/// The columns (names, types) and rows of `unnest(args…)`. The arguments
/// read no outer column: those were substituted before this.
pub(crate) fn rows(
    args: &[Expr],
    cat: &Catalog,
) -> Result<(Vec<String>, Vec<DataType>, Vec<Row<'static>>), EngineError> {
    let empty: Vec<ColumnSchema> = Vec::new();
    let ctx = EvalContext::new(&empty, None).with_catalog(cat);
    let none = Row::new(Vec::new());
    let (mut names, mut types) = (Vec::new(), Vec::new());
    // each argument's rows, as wide as the columns it gives
    let mut parts: Vec<(usize, Vec<Row<'static>>)> = Vec::with_capacity(args.len());
    for a in args {
        let v = eval::eval_expr(a, &none, &ctx).map_err(EngineError::Eval)?;
        if let Value::RecordArray(items) = &v
            && let Some(expanded) = super::record_unnest::expand(items, &[])
        {
            let (n, t, rows) = expanded?;
            parts.push((n.len(), rows));
            names.extend(n);
            types.extend(t);
            continue;
        }
        let (ty, items) = if v.is_null() {
            (DataType::Text, Vec::new())
        } else if let Some(items) = crate::eval::values::array_elements(&v) {
            let ty = (crate::describe::srf_types::unnested_srf_type(a))
                .or_else(|| v.data_type().and_then(crate::describe::array_element_type));
            (ty.unwrap_or(DataType::Text), items)
        } else {
            return Err(EngineError::Unsupported(alloc::format!(
                "unnest() expects array arguments, got {}",
                crate::conversions::pg_type_name_for_error_opt(v.data_type())
            )));
        };
        names.push(String::from("unnest"));
        types.push(ty);
        parts.push((
            1,
            items
                .into_iter()
                .map(|e| Row::new(alloc::vec![e]))
                .collect(),
        ));
    }
    let longest = parts.iter().map(|(_, r)| r.len()).max().unwrap_or(0);
    let row = |i: usize| {
        let cell = |(w, rows): &(usize, Vec<Row<'static>>)| match rows.get(i) {
            Some(r) => r.values.clone(),
            None => alloc::vec![Value::Null; *w],
        };
        Row::new(parts.iter().flat_map(cell).collect())
    };
    Ok((names, types, (0..longest).map(row).collect()))
}

/// The column names of `unnest(args…)` before the statement runs; `None`
/// when an argument's rows have no type to tell them.
pub(crate) fn names(args: &[Expr], cat: &Catalog, ordinality: bool) -> Option<Vec<String>> {
    use crate::column_type::anon_record::{Of, of};
    let mut out = Vec::new();
    for a in args {
        match of(Some(cat), a, &[]) {
            Some((Of::Type(key), true)) => {
                let def = crate::plpgsql::row_types::composite_def(cat, &key)?;
                out.extend(def.fields.iter().map(|(n, _)| n.clone()));
            }
            Some(_) => return None,
            None => out.push(String::from("unnest")),
        }
    }
    if ordinality {
        out.push(String::from("ordinality"));
    }
    Some(out)
}

/// The columns of the item `t`, `unnest(args…)`, whose arrays read the
/// `outer` columns: typed by the arrays, named by its column list first.
pub(crate) fn schema(
    t: &spg_sql::ast::TableRef,
    args: &[Expr],
    outer: &[ColumnSchema],
    cat: &Catalog,
) -> Vec<ColumnSchema> {
    use crate::column_type::anon_record::{Of, of};
    let mut out = Vec::new();
    for a in args {
        let fields = match of(Some(cat), a, outer) {
            Some((Of::Type(key), true)) => crate::plpgsql::row_types::composite_def(cat, &key),
            _ => None,
        };
        match fields {
            Some(def) => out
                .extend((def.fields.iter()).map(|(n, ty)| ColumnSchema::new(n.clone(), *ty, true))),
            None => {
                let ty = crate::describe::describe_expr_type(a, outer)
                    .and_then(crate::describe::array_element_type);
                out.push(ColumnSchema::new(
                    String::from("unnest"),
                    ty.unwrap_or(DataType::Text),
                    true,
                ));
            }
        }
    }
    if t.with_ordinality {
        out.push(ColumnSchema::new(
            String::from("ordinality"),
            DataType::BigInt,
            false,
        ));
    }
    crate::derived_names::rename(&mut out, t);
    out
}

/// One array's elements as one column's rows, typed by the first element that has a type.
pub(crate) fn one(v: &Value<'_>) -> (DataType, Vec<Row<'static>>) {
    let elems = eval::values::array_elements(v).unwrap_or_default();
    // with no element to tell, the array's own type (an empty `date[]`)
    let dt = (elems.iter().find_map(Value::data_type))
        .or_else(|| v.data_type().and_then(crate::describe::array_element_type));
    let rows = elems
        .into_iter()
        .map(|e| Row::new(alloc::vec![e]))
        .collect();
    (dt.unwrap_or(DataType::Text), rows)
}
