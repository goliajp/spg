//! Uniqueness keys of composite columns.
//!
//! A table stores a composite column as a JSON object and an array of a
//! composite type as the text of each record. Compared as stored, two
//! records `=` calls equal, `(1.0,a)` and `(1.00,a)`, are two keys. A key
//! cell of such a column is therefore read back as a record (or an array
//! of records), which the key encoding compares by its field values, and
//! which a refusal quotes as PostgreSQL does: `Key (r)=((1.00,a))`.

use alloc::vec::Vec;

use spg_storage::{Catalog, Row, Value};

use crate::aggregate;

/// `v`, a cell of column `pos`, as a record when the column holds a
/// composite type `cat` knows; `None` keeps the cell as it is.
pub(super) fn record_cell(
    v: &Value<'_>,
    pos: usize,
    schema: &spg_storage::TableSchema,
    cat: Option<&Catalog>,
) -> Option<Value<'static>> {
    let cat = cat?;
    let type_name = schema.columns.get(pos)?.user_composite_type.as_deref()?;
    match v {
        Value::Json(_) | Value::Text(_) => {
            let ctx = crate::eval::EvalContext::new(&[], None).with_catalog(cat);
            crate::eval::resolve::json_to_composite(v, type_name, &ctx)
        }
        Value::TextArray(items) => {
            let def = crate::plpgsql::row_types::composite_def(cat, type_name)?;
            crate::record_array::stored_of_type(items.clone(), &def, cat).ok()
        }
        _ => None,
    }
}

/// Cell `pos` of `values` as a refusal quotes it: a record for a
/// composite column, as stored otherwise.
pub(super) fn shown_cell(
    values: &[Value<'static>],
    pos: usize,
    schema: &spg_storage::TableSchema,
    cat: &Catalog,
) -> Value<'static> {
    let v = values.get(pos).unwrap_or(&Value::Null);
    record_cell(v, pos, schema, Some(cat)).unwrap_or_else(|| v.clone())
}

/// Whether two folded keys are the same key: equal values, or records
/// whose fields are equal (`1.0` and `1.00`).
pub(crate) fn same_key(a: &[Value<'static>], b: &[Value<'static>]) -> bool {
    a == b
        || (a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_key_cell(a, b)))
        || (a.iter().any(holds_records) && aggregate::encode_key(a) == aggregate::encode_key(b))
}

pub(super) fn same_key_cell(a: &Value<'_>, b: &Value<'_>) -> bool {
    a == b
        || (!crate::replay_mode::older_release()
            && matches!((a, b), (Value::Json(_), Value::Json(_)))
            && crate::json::equals(a, b).is_ok_and(|same| same))
}

fn holds_records(v: &Value<'_>) -> bool {
    matches!(v, Value::Composite(_) | Value::RecordArray(_))
}

/// The cells of `columns` an ON CONFLICT arbiter compares, records read
/// back from a composite column.
pub(crate) fn conflict_key(
    catalog: &Catalog,
    table: &spg_storage::Table,
    columns: &[usize],
    values: &[Value<'static>],
) -> Vec<Value<'static>> {
    (columns.iter())
        .map(|&c| shown_cell(values, c, table.schema(), catalog))
        .collect()
}

/// Whether one of `columns` holds a composite type.
pub(super) fn any_composite(table: &spg_storage::Table, columns: &[usize]) -> bool {
    let schema = table.schema();
    (columns.iter())
        .any(|&c| (schema.columns.get(c)).is_some_and(|col| col.user_composite_type.is_some()))
}

/// The first live hot row `keep` takes whose `columns` hold `key`,
/// compared as records, for an ON CONFLICT key over a composite column.
pub(super) fn first_row_with_key(
    catalog: &Catalog,
    table: &spg_storage::Table,
    columns: &[usize],
    key: &[&Value],
    keep: &dyn Fn(&Row<'static>) -> bool,
    live: &spg_storage::snapshot::Snapshot,
) -> Option<usize> {
    let schema = table.schema();
    let fold = |cells: &mut dyn Iterator<Item = (usize, &Value)>| -> Vec<Value<'static>> {
        cells
            .map(|(c, v)| {
                record_cell(v, c, schema, Some(catalog)).unwrap_or_else(|| v.clone().into_owned())
            })
            .collect()
    };
    let want = fold(&mut columns.iter().copied().zip(key.iter().copied()));
    let row_key = |r: &Row<'static>| {
        fold(
            &mut columns
                .iter()
                .map(|&c| (c, r.values.get(c).unwrap_or(&Value::Null))),
        )
    };
    (table.rows().iter().enumerate()).position(|(ri, r)| {
        table.is_row_visible(ri, live) && same_key(&row_key(r), &want) && keep(r)
    })
}
