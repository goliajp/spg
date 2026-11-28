//! PostgreSQL 18.6's own indexes, TOAST relations and catalog constraints
//! in the catalogs that list them: `pg_class`, `pg_index`, `pg_attribute`,
//! `pg_constraint`, `pg_depend` and `pg_indexes`, each row in the shape of
//! the catalog SPG builds, filled column by column from PostgreSQL's.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, DataType, Row, Value};

use super::system_index_rows as data;

/// PostgreSQL's rows `rows` of `columns`, in `schema`'s shape: each column
/// from the one of its name, NULL where PostgreSQL has none; those `keep`
/// takes by their first cell.
fn shaped(
    columns: &[&str],
    rows: &[&[Option<&'static str>]],
    schema: &[ColumnSchema],
    keep: impl Fn(i64) -> bool,
) -> Vec<Row<'static>> {
    let at: Vec<Option<usize>> = (schema.iter())
        .map(|c| columns.iter().position(|n| *n == c.name))
        .collect();
    (rows.iter())
        .filter(|r| keep(oid(r[0])))
        .map(|r| {
            let cells = schema
                .iter()
                .zip(&at)
                .map(|(c, i)| match i.and_then(|i| r[i]) {
                    Some(text) => cell(c.ty, text),
                    None => Value::Null,
                });
            Row::new(cells.collect())
        })
        .collect()
}

fn oid(text: Option<&str>) -> i64 {
    text.and_then(|t| t.parse().ok()).unwrap_or(0)
}

/// PostgreSQL's text of a value as one of type `ty`.
fn cell(ty: DataType, text: &'static str) -> Value<'static> {
    let number = || {
        text.parse::<i64>()
            .expect("an integer in PostgreSQL's catalog")
    };
    let list = |t: &'static str| -> Vec<&'static str> {
        let t = t.trim_start_matches('{').trim_end_matches('}');
        if t.is_empty() {
            Vec::new()
        } else {
            t.split(',').collect()
        }
    };
    match ty {
        DataType::Oid | DataType::BigInt | DataType::RegClass | DataType::RegProc => {
            Value::BigInt(number())
        }
        DataType::Int => Value::Int(i32::try_from(number()).expect("an int4")),
        DataType::SmallInt => Value::SmallInt(i16::try_from(number()).expect("an int2")),
        DataType::Bool => Value::Bool(matches!(text, "true" | "t")),
        DataType::Real => Value::Real(text.parse().expect("a float4")),
        DataType::Char1 => Value::Char1(text.as_bytes().first().copied().unwrap_or(0)),
        DataType::Int2Vector => Value::Int2Vector(
            (text.split_whitespace())
                .map(|n| n.parse().expect("an int2"))
                .collect(),
        ),
        DataType::OidVector => Value::OidVector(
            (text.split_whitespace())
                .map(|n| n.parse().expect("an oid"))
                .collect(),
        ),
        DataType::SmallIntArray => Value::SmallIntArray(
            list(text)
                .into_iter()
                .map(|n| Some(n.parse().expect("an int2")))
                .collect(),
        ),
        DataType::TextArray => Value::TextArray(
            list(text)
                .into_iter()
                .map(|s| Some(String::from(s)))
                .collect(),
        ),
        _ => Value::text(text),
    }
}

/// `pg_class`'s rows, in its shape before PostgreSQL 18's columns are spliced in.
pub(super) fn pg_class_rows(
    schema: &[ColumnSchema],
    keep: impl Fn(i64) -> bool,
) -> Vec<Row<'static>> {
    shaped(data::PG_CLASS_COLUMNS, data::PG_CLASS_ROWS, schema, keep)
}

pub(super) fn pg_index_rows(schema: &[ColumnSchema]) -> Vec<Row<'static>> {
    shaped(data::PG_INDEX_COLUMNS, data::PG_INDEX_ROWS, schema, |_| {
        true
    })
}

pub(super) fn pg_attribute_rows(
    schema: &[ColumnSchema],
    keep: impl Fn(i64) -> bool,
) -> Vec<Row<'static>> {
    shaped(
        data::PG_ATTRIBUTE_COLUMNS,
        data::PG_ATTRIBUTE_ROWS,
        schema,
        keep,
    )
}

pub(super) fn pg_constraint_rows(schema: &[ColumnSchema]) -> Vec<Row<'static>> {
    shaped(
        data::PG_CONSTRAINT_COLUMNS,
        data::PG_CONSTRAINT_ROWS,
        schema,
        |_| true,
    )
}

pub(super) fn pg_depend_rows(schema: &[ColumnSchema]) -> Vec<Row<'static>> {
    shaped(
        data::PG_DEPEND_COLUMNS,
        data::PG_DEPEND_ROWS,
        schema,
        |_| true,
    )
}

/// The cell `column` of the `pg_class` row `row`.
fn class_cell(row: &[Option<&'static str>], column: &str) -> Option<&'static str> {
    let at = data::PG_CLASS_COLUMNS.iter().position(|n| *n == column)?;
    row[at]
}

/// The TOAST table of the catalog `table`: `pg_toast.pg_toast_<table>`.
pub(super) fn toast_of(table: i64) -> i64 {
    let name = alloc::format!("pg_toast_{table}");
    (data::PG_CLASS_ROWS.iter())
        .find(|r| class_cell(r, "relname") == Some(name.as_str()))
        .map_or(0, |r| oid(r[0]))
}

/// `pg_indexes`' rows for pg_catalog's indexes: on a shared catalog in `pg_global`.
pub(super) fn pg_indexes_rows() -> Vec<Row<'static>> {
    let index_col = |c: &str| data::PG_INDEX_COLUMNS.iter().position(|n| *n == c);
    let (Some(ix), Some(rel)) = (index_col("indexrelid"), index_col("indrelid")) else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    for r in data::PG_INDEX_ROWS {
        let (index, table) = (oid(r[ix]), oid(r[rel]));
        let Some((table_name, 11)) = super::builtin_relations::named(table) else {
            continue;
        };
        let class = data::PG_CLASS_ROWS.iter().find(|c| oid(c[0]) == index);
        let (Some(name), Some(def)) = (
            class.and_then(|c| class_cell(c, "relname")),
            indexdef(index, 0, false),
        ) else {
            continue;
        };
        let shared = super::builtin_relations::SHARED_CATALOGS.contains(&table);
        rows.push(Row::new(alloc::vec![
            Value::text("pg_catalog"),
            Value::text(table_name),
            Value::text(name),
            if shared {
                Value::text("pg_global")
            } else {
                Value::Null
            },
            Value::text(def),
        ]));
    }
    rows
}

/// `pg_get_indexdef(oid, column, pretty)` of PostgreSQL's index `oid`:
/// the whole definition for column 0, else that column's expression,
/// empty past the last.
pub(crate) fn indexdef(oid: i64, column: i64, pretty: bool) -> Option<&'static str> {
    let at = data::INDEX_DEFS
        .binary_search_by_key(&oid, |(o, ..)| *o)
        .ok()?;
    let (_, plain, nice, columns) = data::INDEX_DEFS[at];
    Some(match column {
        0 if pretty => nice,
        0 => plain,
        k => (usize::try_from(k - 1).ok())
            .and_then(|i| columns.get(i))
            .copied()
            .unwrap_or(""),
    })
}

/// `pg_get_constraintdef` of PostgreSQL's catalog constraint `oid`, `pretty` or not.
pub(crate) fn constraintdef(oid: i64, pretty: bool) -> Option<&'static str> {
    let at = data::CONSTRAINT_DEFS
        .binary_search_by_key(&oid, |(o, ..)| *o)
        .ok()?;
    let (_, plain, nice) = data::CONSTRAINT_DEFS[at];
    Some(if pretty { nice } else { plain })
}

/// The oid of PostgreSQL's index or TOAST relation `name` in the namespace `namespace`.
pub(crate) fn relation_named(name: &str, namespace: i64) -> Option<i64> {
    let nsp = alloc::format!("{namespace}");
    (data::PG_CLASS_ROWS.iter())
        .find(|r| {
            class_cell(r, "relname") == Some(name)
                && class_cell(r, "relnamespace") == Some(nsp.as_str())
        })
        .map(|r| oid(r[0]))
}

/// The name and namespace of PostgreSQL's index or TOAST relation `oid`.
pub(crate) fn relation_of(oid: i64) -> Option<(&'static str, i64)> {
    let r = data::PG_CLASS_ROWS
        .iter()
        .find(|r| self::oid(r[0]) == oid)?;
    Some((
        class_cell(r, "relname")?,
        self::oid(class_cell(r, "relnamespace")),
    ))
}
