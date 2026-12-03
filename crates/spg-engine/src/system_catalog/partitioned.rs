//! `pg_catalog.pg_partitioned_table`: one row per partitioned table, with
//! its strategy (`r`, `l`, `h`), its key columns as attnums, and each key
//! column's default operator class and collation, as PostgreSQL 18.6 lists
//! them (pg_dump reads partclass to decide whether to name a class).

use alloc::vec::Vec;

use spg_storage::{Catalog, ColumnSchema, DataType, Row, Value};

use super::{attr_collation, attr_type_oid, char1, pg_default_opclass_oid, relation_oid};

/// The columns alone, which the rows and `pg_attribute` both take.
pub(crate) fn pg_partitioned_table_schema() -> Vec<ColumnSchema> {
    alloc::vec![
        ColumnSchema::new("partrelid", DataType::Oid, false),
        ColumnSchema::new("partstrat", DataType::Char1, false),
        ColumnSchema::new("partnatts", DataType::SmallInt, false),
        ColumnSchema::new("partdefid", DataType::Oid, false),
        ColumnSchema::new("partattrs", DataType::Int2Vector, false),
        ColumnSchema::new("partclass", DataType::OidVector, false),
        ColumnSchema::new("partcollation", DataType::OidVector, false),
        ColumnSchema::new("partexprs", DataType::PgNodeTree, true),
    ]
}

pub(crate) fn synth_pg_partitioned_table(cat: &Catalog) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    use spg_storage::{PartitionKind, PartitionRole};
    let schema = pg_partitioned_table_schema();
    let mut rows: Vec<Row<'static>> = Vec::new();
    for tname in cat.visible_relation_keys() {
        // 9.0.0 (C9) — the loop walks KEYS; `tname` is the name a client
        // reads and `nsp` the schema column it belongs in, while every
        // catalog lookup below goes on `key`.
        let key = tname;
        let nsp = alloc::string::String::from(cat.listed_schema(&key));
        let Some(tname) = cat.listed_name(&key).map(alloc::string::String::from) else {
            continue;
        };
        let Some(t) = cat.get_by_key(&key) else {
            continue;
        };
        let Some(PartitionRole::Parent {
            kind,
            key_column_positions,
            ..
        }) = t.schema().partitioned_as()
        else {
            continue;
        };
        let Some(oid) = relation_oid(cat, &tname) else {
            continue;
        };
        let strat = match kind {
            PartitionKind::Range => "r",
            PartitionKind::List => "l",
            PartitionKind::Hash => "h",
        };
        let attrs = key_column_positions
            .iter()
            .map(|p| t.schema().attnum_of(*p))
            .collect();
        // each key column's default operator class (hash, else btree) and collation
        let am = if matches!(kind, PartitionKind::Hash) {
            "hash"
        } else {
            "btree"
        };
        let cols: Vec<&ColumnSchema> = key_column_positions
            .iter()
            .map(|p| &t.schema().columns[*p])
            .collect();
        let class = |c: &&ColumnSchema| {
            let ty = attr_type_oid(cat, c);
            let ty = if crate::conversions::array_element_type(c.ty).is_some() {
                2277
            } else {
                ty
            };
            u32::try_from(pg_default_opclass_oid(am, ty).unwrap_or(0)).unwrap_or(0)
        };
        let collation = |c: &&ColumnSchema| u32::try_from(attr_collation(cat, c)).unwrap_or(0);
        let default = (crate::partition::children_of_parent(cat, &key).iter())
            .find(|c| {
                crate::partition::keyed(cat, c).is_some_and(|t| {
                    matches!(
                        t.schema().partition_role,
                        Some(PartitionRole::Default { .. })
                    )
                })
            })
            .and_then(|c| relation_oid(cat, c));
        rows.push(Row::new(alloc::vec![
            Value::BigInt(oid),
            char1(strat),
            Value::SmallInt(i16::try_from(key_column_positions.len()).unwrap_or(1)),
            Value::BigInt(default.unwrap_or(0)),
            Value::Int2Vector(attrs),
            Value::OidVector(cols.iter().map(class).collect()),
            Value::OidVector(cols.iter().map(collation).collect()),
            Value::Null, // partexprs — SPG partitions on columns, not expressions
        ]));
    }
    (schema, rows)
}
