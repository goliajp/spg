//! MySQL's `information_schema.table_constraints` and `key_column_usage`,
//! as MySQL 9.7 lists them: catalog `def`, the database as the schema,
//! every primary key `PRIMARY`, and every unique index a UNIQUE constraint
//! (one `CREATE UNIQUE INDEX` made, or a prefixed key, as much as one a
//! constraint declares).

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, ColumnSchema, DataType, Row, Table, Value};

use crate::mysql_denial::held::Held;

use super::{CatalogIndex, catalog_indexes, mysql_index_name, pg_check_connames};

fn text(n: &str) -> ColumnSchema {
    ColumnSchema::new(n, DataType::Text, false)
}

/// Each listed table, by its key, with the name a client reads.
fn tables<'a>(cat: &'a Catalog, held: &Held<'_>) -> Vec<(String, String, &'a Table)> {
    (held.tables(cat).into_iter())
        .filter_map(|key| {
            let shown = String::from(cat.listed_name(&key)?);
            let t = cat.get_by_key(&key)?;
            Some((key, shown, t))
        })
        .collect()
}

/// The unique indexes of the table stored under `key`, PRIMARY first.
fn unique_keys<'a>(all: &'a [CatalogIndex], key: &str) -> impl Iterator<Item = &'a CatalogIndex> {
    all.iter().filter(move |i| i.table == key && i.is_unique)
}

/// MySQL's name for a foreign key that was given none.
fn fk_name(fk: &spg_storage::ForeignKeyConstraint, table: &str, i: usize) -> String {
    fk.name
        .clone()
        .unwrap_or_else(|| alloc::format!("{table}_ibfk_{}", i + 1))
}

pub(crate) fn mysql_table_constraints(
    cat: &Catalog,
    db: &str,
    held: &Held<'_>,
) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    let schema = [
        "constraint_catalog",
        "constraint_schema",
        "constraint_name",
        "table_schema",
    ]
    .into_iter()
    .chain(["table_name", "constraint_type", "enforced"])
    .map(text)
    .collect();
    let all = catalog_indexes(cat);
    let mut rows = Vec::new();
    let row = |name: String, table: &str, kind: &str| {
        Row::new(alloc::vec![
            Value::text("def"),
            Value::text(String::from(db)),
            Value::text(name),
            Value::text(String::from(db)),
            Value::text(String::from(table)),
            Value::text(String::from(kind)),
            Value::text("YES"),
        ])
    };
    for (key, shown, t) in tables(cat, held) {
        for idx in unique_keys(&all, &key) {
            // a prefixed PRIMARY KEY is the unique index named PRIMARY
            let kind = if super::mysql_is_primary(idx) {
                "PRIMARY KEY"
            } else {
                "UNIQUE"
            };
            rows.push(row(mysql_index_name(idx), &shown, kind));
        }
        for (i, fk) in t.schema().foreign_keys.iter().enumerate() {
            rows.push(row(fk_name(fk, &shown, i), &shown, "FOREIGN KEY"));
        }
        for name in pg_check_connames(t, &shown, &t.schema().checks) {
            rows.push(row(name, &shown, "CHECK"));
        }
    }
    (schema, rows)
}

pub(crate) fn mysql_key_column_usage(
    cat: &Catalog,
    db: &str,
    held: &Held<'_>,
) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    let int = |n: &str, nullable| ColumnSchema::new(n, DataType::Int, nullable);
    let opt = |n: &str| ColumnSchema::new(n, DataType::Text, true);
    let schema = alloc::vec![
        text("constraint_catalog"),
        text("constraint_schema"),
        text("constraint_name"),
        text("table_catalog"),
        text("table_schema"),
        text("table_name"),
        text("column_name"),
        int("ordinal_position", false),
        int("position_in_unique_constraint", true),
        opt("referenced_table_schema"),
        opt("referenced_table_name"),
        opt("referenced_column_name"),
    ];
    let all = catalog_indexes(cat);
    let mut rows = Vec::new();
    let row = |name: &str, table: &str, column: &str, at: usize, refs: [Value<'static>; 4]| {
        let mut v = alloc::vec![
            Value::text("def"),
            Value::text(String::from(db)),
            Value::text(String::from(name)),
            Value::text("def"),
            Value::text(String::from(db)),
            Value::text(String::from(table)),
            Value::text(String::from(column)),
            Value::Int(i32::try_from(at + 1).unwrap_or(i32::MAX)),
        ];
        v.extend(refs);
        Row::new(v)
    };
    let none = || [Value::Null, Value::Null, Value::Null, Value::Null];
    for (key, shown, t) in tables(cat, held) {
        let listed = held.lists_column(&key);
        let col = |p: usize| {
            let column = t.schema().columns.get(p).filter(|_| listed(p));
            column.map(|c| c.name.clone())
        };
        for idx in unique_keys(&all, &key) {
            let name = mysql_index_name(idx);
            for (k, &p) in idx.columns.iter().enumerate() {
                if let Some(c) = col(p) {
                    rows.push(row(&name, &shown, &c, k, none()));
                }
            }
        }
        for (i, fk) in t.schema().foreign_keys.iter().enumerate() {
            let parent = cat.get_written(&fk.parent_table, true);
            let parent_shown = cat
                .listed_name(&fk.parent_table)
                .unwrap_or(&fk.parent_table);
            for (k, (&local, &p)) in fk.local_columns.iter().zip(&fk.parent_columns).enumerate() {
                let (Some(c), Some(pc)) =
                    (col(local), parent.and_then(|pt| pt.schema().columns.get(p)))
                else {
                    continue;
                };
                // where the referenced column sits in the parent's key, which need not be
                // where it sits in this key's own list
                let in_key = (parent.and_then(|pt| {
                    (pt.schema().uniqueness_constraints.iter())
                        .find(|uc| {
                            uc.columns.len() == fk.parent_columns.len()
                                && fk.parent_columns.iter().all(|c| uc.columns.contains(c))
                        })
                        .and_then(|uc| uc.columns.iter().position(|&c| c == p))
                }))
                .unwrap_or(k);
                let refs = [
                    Value::Int(i32::try_from(in_key + 1).unwrap_or(i32::MAX)),
                    Value::text(String::from(db)),
                    Value::text(String::from(parent_shown)),
                    Value::text(pc.name.clone()),
                ];
                rows.push(row(&fk_name(fk, &shown, i), &shown, &c, k, refs));
            }
        }
    }
    (schema, rows)
}

fn rule(a: spg_storage::FkAction) -> &'static str {
    match a {
        spg_storage::FkAction::NoAction => "NO ACTION",
        spg_storage::FkAction::Restrict => "RESTRICT",
        spg_storage::FkAction::Cascade => "CASCADE",
        spg_storage::FkAction::SetNull => "SET NULL",
        spg_storage::FkAction::SetDefault => "SET DEFAULT",
    }
}

/// MySQL's `information_schema.referential_constraints`: one row per
/// foreign key, naming the parent's key as SHOW INDEX names it (`PRIMARY`).
pub(crate) fn mysql_referential_constraints(
    cat: &Catalog,
    db: &str,
    held: &Held<'_>,
) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    let schema = ["constraint_catalog", "constraint_schema", "constraint_name"]
        .into_iter()
        .chain([
            "unique_constraint_catalog",
            "unique_constraint_schema",
            "unique_constraint_name",
        ])
        .chain([
            "match_option",
            "update_rule",
            "delete_rule",
            "table_name",
            "referenced_table_name",
        ])
        .map(text)
        .collect();
    let all = catalog_indexes(cat);
    let mut rows = Vec::new();
    for (_, shown, t) in tables(cat, held) {
        for (i, fk) in t.schema().foreign_keys.iter().enumerate() {
            let parent_key = cat
                .get_written(&fk.parent_table, true)
                .map(|p| p.schema().name.clone());
            let key = (all.iter())
                .find(|k| {
                    Some(&k.table) == parent_key.as_ref()
                        && k.is_unique
                        && k.columns.len() == fk.parent_columns.len()
                        && fk.parent_columns.iter().all(|c| k.columns.contains(c))
                })
                .map(mysql_index_name);
            let parent = cat
                .listed_name(&fk.parent_table)
                .unwrap_or(&fk.parent_table);
            let db = Value::text(String::from(db));
            rows.push(Row::new(alloc::vec![
                Value::text("def"),
                db.clone(),
                Value::text(fk_name(fk, &shown, i)),
                Value::text("def"),
                db,
                key.map_or(Value::Null, Value::text),
                Value::text("NONE"),
                Value::text(rule(fk.on_update)),
                Value::text(rule(fk.on_delete)),
                Value::text(shown.clone()),
                Value::text(String::from(parent)),
            ]));
        }
    }
    (schema, rows)
}
