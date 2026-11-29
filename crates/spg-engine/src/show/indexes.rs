//! MySQL's `SHOW INDEX` and `information_schema.statistics`: one row per
//! key part of every index, the two with the same values in their own
//! column orders.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, DataType, Row, StorageError, Table, Value};

use super::cardinality::distinct_prefixes;
use crate::system_catalog::CatalogIndex;
use crate::{Engine, EngineError, QueryResult};

impl Engine {
    /// v7.17.0 Phase 3.P0-60 — `SHOW INDEXES FROM <t>`.
    ///
    /// MySQL's fifteen columns, read by position; the primary key is `PRIMARY` with `Non_unique =
    /// 0` (its uniqueness lives in the table's constraints, not on the index), and what SPG does
    /// not measure takes MySQL's own values for an unanalysed table.
    pub(crate) fn exec_show_indexes(&self, name: &str) -> Result<QueryResult, EngineError> {
        let t = self.active_catalog().get(name).ok_or_else(|| {
            EngineError::Storage(StorageError::TableNotFound { name: name.into() })
        })?;
        let all = crate::system_catalog::catalog_indexes(self.active_catalog());
        let rows = self.index_rows(&all, t, name, name);
        let columns = alloc::vec![
            ColumnSchema::new("Table", DataType::Text, false),
            ColumnSchema::new("Non_unique", DataType::Int, false),
            ColumnSchema::new("Key_name", DataType::Text, false),
            ColumnSchema::new("Seq_in_index", DataType::Int, false),
            ColumnSchema::new("Column_name", DataType::Text, false),
            ColumnSchema::new("Collation", DataType::Text, true),
            ColumnSchema::new("Cardinality", DataType::BigInt, true),
            ColumnSchema::new("Sub_part", DataType::Int, true),
            ColumnSchema::new("Packed", DataType::Text, true),
            ColumnSchema::new("Null", DataType::Text, false),
            ColumnSchema::new("Index_type", DataType::Text, false),
            ColumnSchema::new("Comment", DataType::Text, false),
            ColumnSchema::new("Index_comment", DataType::Text, false),
            ColumnSchema::new("Visible", DataType::Text, false),
            ColumnSchema::new("Expression", DataType::Text, true),
        ];
        Ok(QueryResult::Rows { columns, rows })
    }

    /// The SHOW INDEX rows of table `t`, found by `lookup`, shown as `shown`.
    fn index_rows(
        &self,
        all: &[CatalogIndex],
        t: &Table,
        lookup: &str,
        shown: &str,
    ) -> Vec<Row<'static>> {
        // from `catalog_indexes`, which tells a constraint's index from a declared one
        // and lists a key no single index covers (`PRIMARY KEY (a, b)`) once
        let mut push_index = |idx: &crate::system_catalog::CatalogIndex,
                              rows: &mut Vec<Row<'static>>| {
            let key_name = crate::system_catalog::mysql_index_name(idx);
            let cardinality = distinct_prefixes(t, idx);
            for (seq, pos) in idx.columns.iter().enumerate() {
                let col = t
                    .schema()
                    .columns
                    .get(*pos)
                    .map_or("?".into(), |c| c.name.clone());
                let nullable = t.schema().columns.get(*pos).is_none_or(|c| c.nullable);
                rows.push(Row::new(alloc::vec![
                    Value::text::<String>(shown.into()),
                    Value::Int(i32::from(!idx.is_unique)),
                    Value::text(key_name.clone()),
                    Value::Int(i32::try_from(seq + 1).unwrap_or(1)),
                    Value::text(col),
                    Value::text(
                        if descending_part(&idx.name, self.active_catalog(), lookup, seq) {
                            "D"
                        } else {
                            "A"
                        }
                    ),
                    Value::BigInt(cardinality.get(seq).copied().unwrap_or(0)),
                    // Sub_part: the declared prefix, `KEY kb (b(4))`
                    prefix_of(&idx.name, self.active_catalog(), lookup, seq)
                        .map_or(Value::Null, |p| {
                            Value::Int(i32::try_from(p).unwrap_or(0))
                        }),
                    Value::Null,
                    Value::text(if nullable {
                        "YES".into()
                    } else {
                        String::new()
                    }),
                    Value::text("BTREE"),
                    Value::text(String::new()),
                    Value::text(String::new()),
                    Value::text("YES"),
                    Value::Null,
                ]));
            }
        };
        let mut rows: Vec<Row<'static>> = Vec::new();
        // PRIMARY, then the other unique keys as they were made, then the rest
        let rank = |i: &crate::system_catalog::CatalogIndex| match (i.is_primary, i.is_unique) {
            (true, _) => (0, 0),
            (false, true) => (1, i.backs_constraint.unwrap_or(usize::MAX)),
            (false, false) => (2, 0),
        };
        // an index records its table's key, a created database's included
        let key = &t.schema().name;
        let mut listed: Vec<_> = all.iter().filter(|i| &i.table == key).collect();
        listed.sort_by_key(|i| rank(i));
        for idx in listed {
            push_index(idx, &mut rows);
        }
        rows
    }

    /// `information_schema.statistics`: the SHOW INDEX rows of every table,
    /// in MySQL 9.7's eighteen columns.
    pub(crate) fn synth_info_statistics(&self) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
        let text = |n: &str, nullable| ColumnSchema::new(n, DataType::Text, nullable);
        let schema = alloc::vec![
            text("table_catalog", false),
            text("table_schema", false),
            text("table_name", false),
            ColumnSchema::new("non_unique", DataType::Int, false),
            text("index_schema", false),
            text("index_name", false),
            ColumnSchema::new("seq_in_index", DataType::Int, false),
            text("column_name", true),
            text("collation", true),
            ColumnSchema::new("cardinality", DataType::BigInt, true),
            ColumnSchema::new("sub_part", DataType::Int, true),
            text("packed", true),
            text("nullable", false),
            text("index_type", false),
            text("comment", false),
            text("index_comment", false),
            text("is_visible", false),
            text("expression", true),
        ];
        let cat = self.active_catalog();
        let all = crate::system_catalog::catalog_indexes(cat);
        let db = self.mysql_schema_name();
        let mut rows = Vec::new();
        for key in cat.visible_relation_keys() {
            let (Some(t), Some(shown)) = (cat.get_by_key(&key), cat.listed_name(&key)) else {
                continue;
            };
            for row in self.index_rows(&all, t, &key, shown) {
                let mut v = row.values.into_iter();
                let (table, non_unique, index) = (v.next(), v.next(), v.next());
                let mut out = alloc::vec![Value::text("def"), Value::text(db.clone())];
                out.extend([table, non_unique].into_iter().flatten());
                out.push(Value::text(db.clone()));
                out.extend(index);
                out.extend(v);
                rows.push(Row::new(out));
            }
        }
        (schema, rows)
    }
}

/// v7.40.0 — the declared MySQL prefix of a named index on a table.
///
/// `catalog_indexes` synthesises rows for constraints that have no
/// storage index, so it cannot carry one; the length lives on the
/// storage index and is looked up by name.
fn descending_part(idx_name: &str, cat: &spg_storage::Catalog, table: &str, part: usize) -> bool {
    (cat.get(table)
        .and_then(|t| t.indices().iter().find(|i| i.name == idx_name)))
    .is_some_and(|i| i.part_descending(part))
}

fn prefix_of(idx_name: &str, cat: &spg_storage::Catalog, table: &str, part: usize) -> Option<u32> {
    cat.get(table)?
        .indices()
        .iter()
        .find(|i| i.name == idx_name)?
        .part_prefix(part)
}
