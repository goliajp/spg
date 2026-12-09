//! The one-column function entries of a ROWS FROM list and their parallel rows.

use alloc::string::ToString;
use alloc::vec::Vec;

use spg_sql::ast::{CallSyntax, Expr, TableRef};
use spg_storage::{Catalog, ColumnSchema, DataType, Row, Value};

use crate::describe;
use crate::{Engine, EngineError, eval};

use super::array_value_to_elements;

struct EntryColumn<'a> {
    name: &'a str,
    ty: Option<DataType>,
}

/// Describe the columns before any function emits a row.
pub(crate) fn columns(item: &TableRef, catalog: &Catalog) -> Option<Vec<ColumnSchema>> {
    columns_in(item, catalog, &[])
}

/// [`columns`], the arguments read against `outer`, the columns a LATERAL
/// list reads from the items before it.
pub(crate) fn columns_in(
    item: &TableRef,
    catalog: &Catalog,
    outer: &[ColumnSchema],
) -> Option<Vec<ColumnSchema>> {
    let entries = item.rows_from.as_ref()?;
    let mut cols: Vec<_> = entries
        .iter()
        .map(|(name, args)| {
            let col = entry_column(name, args, catalog, outer);
            ColumnSchema::new(col.name, col.ty.unwrap_or(DataType::Text), true)
        })
        .collect();
    if item.with_ordinality {
        cols.push(ordinality());
    }
    for (col, alias) in cols.iter_mut().zip(&item.unnest_column_aliases) {
        col.name.clone_from(alias);
    }
    Some(cols)
}

fn entry_column<'a>(
    name: &'a str,
    args: &'a [Expr],
    catalog: &Catalog,
    outer: &[ColumnSchema],
) -> EntryColumn<'a> {
    let (name, args) = TableRef::rows_from_call(name, args);
    let ty = match (name, args) {
        ("unnest", [array]) => array_element(array, catalog, outer),
        ("generate_series", args) => {
            Some(describe::series::series_type(args, outer, Some(catalog)))
        }
        ("generate_subscripts", _) => Some(DataType::Int),
        ("jsonb_array_elements", _) => Some(DataType::Jsonb),
        ("json_array_elements", _) => Some(DataType::Json),
        (
            "string_to_table"
            | "regexp_split_to_table"
            | "jsonb_array_elements_text"
            | "json_array_elements_text"
            | "jsonb_object_keys"
            | "json_object_keys"
            | "skeys"
            | "svals",
            _,
        ) => Some(DataType::Text),
        _ => describe::series::srf_call_type(&call(name, args), outer, Some(catalog)),
    };
    EntryColumn { name, ty }
}

fn array_element(array: &Expr, catalog: &Catalog, outer: &[ColumnSchema]) -> Option<DataType> {
    if let Expr::Array(items) = array {
        return crate::catalog_deparse::element_type(items, outer);
    }
    let array = describe::describe_expr_in(array, outer, Some(catalog))?.ty;
    describe::array_element_type(array)
}

fn ordinality() -> ColumnSchema {
    ColumnSchema::new("ordinality", DataType::BigInt, false)
}

fn call(name: &str, args: &[Expr]) -> Expr {
    Expr::FunctionCall {
        syntax: CallSyntax::Written,
        name: name.to_string(),
        args: args.to_vec(),
    }
}

impl Engine {
    pub(crate) fn rows_from_rows(
        &self,
        item: &TableRef,
    ) -> Result<(Vec<Row<'static>>, Vec<ColumnSchema>), EngineError> {
        let entries = item
            .rows_from
            .as_ref()
            .expect("caller checks for ROWS FROM");
        let ctx = self.ev_ctx(&[], None);
        let dummy = Row::new(Vec::new());
        let mut lists = Vec::with_capacity(entries.len());
        let mut cols = Vec::with_capacity(entries.len() + usize::from(item.with_ordinality));
        for (name, args) in entries {
            let values = if matches!(name.as_str(), "__array" | "__rows_from_unnest") {
                let array = eval::eval_expr(&args[0], &dummy, &ctx).map_err(EngineError::Eval)?;
                array_value_to_elements(&array)?
            } else {
                self.srf_values(&call(name, args), &dummy, &ctx)?
            };
            let col = entry_column(name, args, self.active_catalog(), &[]);
            let ty = col.ty.or_else(|| values.iter().find_map(Value::data_type));
            cols.push(ColumnSchema::new(
                col.name,
                ty.unwrap_or(DataType::Text),
                true,
            ));
            lists.push(values);
        }
        if item.with_ordinality {
            cols.push(ordinality());
        }
        let rows = zip_rows(&lists, item);
        Ok((rows, cols))
    }
}

fn zip_rows(lists: &[Vec<Value<'static>>], item: &TableRef) -> Vec<Row<'static>> {
    let len = lists.iter().map(Vec::len).max().unwrap_or(0);
    (0..len)
        .map(|idx| {
            let mut cells: Vec<_> = lists
                .iter()
                .map(|list| list.get(idx).cloned().unwrap_or(Value::Null))
                .collect();
            if item.with_ordinality {
                cells.push(Value::BigInt(idx as i64 + 1));
            }
            Row::new(cells)
        })
        .collect()
}
