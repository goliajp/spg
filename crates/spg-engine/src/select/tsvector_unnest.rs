//! The source rows an unnest of a text-search vector supplies.

use alloc::{string::ToString, vec::Vec};

use spg_sql::ast::TableRef;
use spg_storage::{Catalog, ColumnSchema, DataType, Row, Value};

pub(crate) fn target(
    item: &TableRef,
    value: &Value<'_>,
    catalog: &Catalog,
) -> Option<(ColumnSchema, Vec<Row<'static>>)> {
    if !item.from_target_list {
        return None;
    }
    let lexemes = match value {
        Value::TsVector(lexemes) => &lexemes[..],
        Value::Null
            if item.unnest_expr.as_ref().is_some_and(|expr| {
                crate::describe::srf_types::is_tsvector(expr, &[], Some(catalog))
            }) =>
        {
            &[]
        }
        _ => return None,
    };
    let mut column = ColumnSchema::new(item.name.clone(), DataType::Jsonb, true);
    column.record_fields = Some(crate::fts::unnest_record_fields());
    let rows = lexemes
        .iter()
        .map(|lexeme| Row::new(alloc::vec![crate::fts::unnest_record(lexeme)]))
        .collect();
    Some((column, rows))
}

pub(crate) fn source(
    item: &TableRef,
    value: &Value<'_>,
    catalog: &Catalog,
) -> Option<(Vec<Row<'static>>, Vec<ColumnSchema>)> {
    if let Some((column, rows)) = target(item, value, catalog) {
        return Some((rows, alloc::vec![column]));
    }
    let Value::TsVector(lexemes) = value else {
        return None;
    };
    let mut columns = alloc::vec![
        ColumnSchema::new("lexeme".to_string(), DataType::Text, true),
        ColumnSchema::new("positions".to_string(), DataType::SmallIntArray, true),
        ColumnSchema::new("weights".to_string(), DataType::TextArray, true),
    ];
    crate::derived_names::rename(&mut columns, item);
    if item.with_ordinality {
        let name = item
            .unnest_column_aliases
            .get(3)
            .cloned()
            .unwrap_or_else(|| "ordinality".to_string());
        columns.push(ColumnSchema::new(name, DataType::BigInt, false));
    }
    let rows = lexemes
        .iter()
        .enumerate()
        .map(|(i, lexeme)| {
            let (positions, weights) = crate::fts::unnest_columns(lexeme);
            let mut values = alloc::vec![Value::text(lexeme.word.clone()), positions, weights];
            if item.with_ordinality {
                values.push(Value::BigInt(i as i64 + 1));
            }
            Row::new(values)
        })
        .collect();
    Some((rows, columns))
}
