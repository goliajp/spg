//! pg_depend's edges to columns, as PostgreSQL 18 records them, which is
//! how `ALTER COLUMN … TYPE` and `DROP COLUMN` find what a column carries:
//! a constraint on each column of its key ('a'), a CHECK also on each
//! column its predicate reads ('n'), a foreign key on the referenced
//! columns and their index ('n'); an index a constraint keeps on the
//! constraint ('i'), any other on its columns and the columns its
//! expressions and predicate read ('a'), and on the table when it has no
//! plain column; a generated column's expression on its own column ('i')
//! and the columns it reads ('n'); a partition key column is internal
//! to its partitioned table ('i').

use alloc::vec::Vec;

use spg_storage::{Catalog, ColumnSchema, Value};

/// `(classid, objid, objsubid)`, what it depends on, and how.
pub(super) type Dep = ((i64, i64, i32), (i64, i64, i32), &'static str);

const PG_CLASS: i64 = 1259;
const PG_CONSTRAINT: i64 = 2606;
const PG_ATTRDEF: i64 = 2604;
/// Below it the objects initdb makes, which PostgreSQL pins and records no edge of.
const FIRST_NORMAL_OID: i64 = 16384;

fn at(schema: &[ColumnSchema], name: &str) -> usize {
    schema
        .iter()
        .position(|c| c.name == name)
        .expect("a column the synthesiser names")
}

fn oid(v: &Value<'_>) -> i64 {
    match v {
        Value::BigInt(n) => *n,
        Value::Int(n) => i64::from(*n),
        _ => 0,
    }
}

fn smallints(v: &Value<'_>) -> Vec<i32> {
    match v {
        Value::SmallIntArray(a) => a.iter().flatten().map(|&n| i32::from(n)).collect(),
        Value::Int2Vector(a) => a.iter().map(|&n| i32::from(n)).collect(),
        _ => Vec::new(),
    }
}

pub(super) fn column_dependencies(cat: &Catalog) -> Vec<Dep> {
    let mut out = partition_key_dependencies(cat);
    let (cs, rows) = super::synth_pg_constraint(cat);
    let col = |n| at(&cs, n);
    let (o, ty, rel, key, frel, fkey, ind) = (
        col("oid"),
        col("contype"),
        col("conrelid"),
        col("conkey"),
        col("confrelid"),
        col("confkey"),
        col("conindid"),
    );
    let mut kept_indexes: Vec<i64> = Vec::new();
    for r in &rows {
        let (me, table) = ((PG_CONSTRAINT, oid(&r.values[o]), 0), oid(&r.values[rel]));
        if table == 0 {
            continue;
        }
        let contype = match &r.values[ty] {
            Value::Char1(b) => char::from(*b),
            _ => ' ',
        };
        for k in smallints(&r.values[key]) {
            out.push((me, (PG_CLASS, table, k), "a"));
            if contype == 'c' {
                out.push((me, (PG_CLASS, table, k), "n"));
            }
        }
        let index = oid(&r.values[ind]);
        if contype == 'f' {
            let referenced = oid(&r.values[frel]);
            for k in smallints(&r.values[fkey]) {
                out.push((me, (PG_CLASS, referenced, k), "n"));
            }
            if index != 0 {
                out.push((me, (PG_CLASS, index, 0), "n"));
            }
        } else if index != 0 {
            out.push(((PG_CLASS, index, 0), me, "i"));
            kept_indexes.push(index);
        }
    }
    let (is, rows) = super::synth_pg_index_raw(cat);
    let col = |n| at(&is, n);
    let (ix, rel, key, exprs, pred) = (
        col("indexrelid"),
        col("indrelid"),
        col("indkey"),
        col("indexprs"),
        col("indpred"),
    );
    for r in &rows {
        let index = oid(&r.values[ix]);
        if kept_indexes.contains(&index) {
            continue;
        }
        let (me, table) = ((PG_CLASS, index, 0), oid(&r.values[rel]));
        if table < FIRST_NORMAL_OID {
            continue;
        }
        let plain: Vec<i32> = smallints(&r.values[key])
            .into_iter()
            .filter(|&k| k != 0)
            .collect();
        let mut read: Vec<i32> = plain.clone();
        for text in [&r.values[exprs], &r.values[pred]] {
            if let Value::Text(t) = text {
                read.extend(columns_read(cat, table, t));
            }
        }
        if plain.is_empty() {
            out.push((me, (PG_CLASS, table, 0), "a"));
        }
        let mut seen: Vec<i32> = Vec::new();
        for k in read {
            if !seen.contains(&k) {
                seen.push(k);
                out.push((me, (PG_CLASS, table, k), "a"));
            }
        }
    }
    out
}

fn partition_key_dependencies(cat: &Catalog) -> Vec<Dep> {
    let mut out = Vec::new();
    for key in cat.visible_relation_keys() {
        let Some(table) = cat.get_by_key(&key) else {
            continue;
        };
        let schema = table.schema();
        let Some(spg_storage::PartitionRole::Parent {
            key_column_positions,
            ..
        }) = schema.partitioned_as()
        else {
            continue;
        };
        let Some(oid) = super::relation_oid(cat, &key) else {
            continue;
        };
        let table = (PG_CLASS, oid, 0);
        out.extend(key_column_positions.iter().map(|&pos| {
            let attnum = i32::from(schema.attnum_of(pos));
            ((PG_CLASS, oid, attnum), table, "i")
        }));
    }
    out
}

/// The attnums of the columns of table `table` (an oid) expression `text` reads.
fn columns_read(cat: &Catalog, table: i64, text: &str) -> Vec<i32> {
    let Some(t) = super::relation_key_for_oid(cat, table).and_then(|k| cat.get_by_key(&k)) else {
        return Vec::new();
    };
    let schema = t.schema();
    (super::referenced_columns(t, text).iter())
        .filter_map(|name| schema.columns.iter().position(|c| c.name == *name))
        .map(|pos| i32::from(schema.attnum_of(pos)))
        .collect()
}

/// A default's edges: a generated column's expression is internal to its
/// column and reads others ('n'); any other default belongs to its column.
pub(super) fn default_dependencies(cat: &Catalog, row: i64, table: i64, attnum: i32) -> Vec<Dep> {
    let me = (PG_ATTRDEF, row, 0);
    let generated = (super::relation_key_for_oid(cat, table).and_then(|k| cat.get_by_key(&k)))
        .and_then(|t| {
            let schema = t.schema();
            let pos =
                (0..schema.columns.len()).find(|&p| i32::from(schema.attnum_of(p)) == attnum)?;
            schema.columns[pos].generated_stored_expr.clone()
        });
    let Some(expr) = generated else {
        return alloc::vec![(me, (PG_CLASS, table, attnum), "a")];
    };
    let mut out: Vec<Dep> = (columns_read(cat, table, &expr).into_iter())
        .map(|k| (me, (PG_CLASS, table, k), "n"))
        .collect();
    out.push((me, (PG_CLASS, table, attnum), "i"));
    out
}

impl crate::Engine {
    /// What `ALTER TABLE … ALTER COLUMN … TYPE` rebuilds, as registry keys in
    /// the order the objects were made: each index and constraint that
    /// depends on a column whose type changes, a constraint's index, and a
    /// foreign key's triggers. PostgreSQL gives them new OIDs.
    pub(crate) fn rebuilt_by_retype(
        &self,
        stmt: &spg_sql::ast::AlterTableStatement,
    ) -> Vec<(spg_storage::OidClass, alloc::string::String)> {
        use spg_sql::ast::AlterTableTarget as T;
        use spg_storage::OidClass as C;
        let cat = self.active_catalog();
        let retyped: Vec<&str> = (stmt.targets.iter())
            .filter_map(|t| match t {
                T::AlterColumnType { column, .. } => Some(column.as_str()),
                _ => None,
            })
            .collect();
        let Some(t) = (!retyped.is_empty()).then(|| cat.get(&stmt.name)).flatten() else {
            return Vec::new();
        };
        let Some(table) = super::relation_oid(cat, &t.schema().name) else {
            return Vec::new();
        };
        let schema = t.schema();
        let attnums: Vec<i32> = (schema.columns.iter().enumerate())
            .filter(|(_, c)| retyped.contains(&c.name.as_str()))
            .map(|(pos, _)| i32::from(schema.attnum_of(pos)))
            .collect();
        let deps = column_dependencies(cat);
        let mut objects: Vec<(i64, i64)> = (deps.iter())
            .filter(|(o, r, _)| {
                r.0 == PG_CLASS && r.1 == table && attnums.contains(&r.2) && o.2 == 0
            })
            .map(|(o, _, _)| (o.0, o.1))
            .collect();
        let constraints: Vec<i64> = (objects.iter())
            .filter(|o| o.0 == PG_CONSTRAINT)
            .map(|o| o.1)
            .collect();
        objects.extend(
            (deps.iter())
                .filter(|(_, r, d)| *d == "i" && r.0 == PG_CONSTRAINT && constraints.contains(&r.1))
                .map(|(o, _, _)| (o.0, o.1)),
        );
        objects.sort_by_key(|o| o.1);
        objects.dedup();
        let number = |oid: i64| u32::try_from(oid).ok();
        let mut keys = Vec::new();
        for (class, oid) in objects {
            let Some(oid) = number(oid) else { continue };
            if class == PG_CONSTRAINT {
                let Some(key) = cat.object_for_oid(C::Constraint, oid) else {
                    continue;
                };
                keys.push((C::Constraint, alloc::string::String::from(key)));
                // a foreign key's internal triggers, keyed under its table (see `ri_key`)
                let triggers = key
                    .split_once('/')
                    .map(|(rel, name)| alloc::format!("{rel}/\0{name}\0"));
                let mut fk: Vec<_> = (cat.oid_keys(C::Trigger).into_iter())
                    .filter(|k| triggers.as_deref().is_some_and(|p| k.starts_with(p)))
                    .collect();
                fk.sort_by_key(|k| cat.oid_of(C::Trigger, k));
                keys.extend(fk.into_iter().map(|k| (C::Trigger, k)));
            } else if let Some((class, key)) = [C::Index, C::ConstraintIndex]
                .into_iter()
                .find_map(|c| Some((c, cat.object_for_oid(c, oid)?)))
            {
                keys.push((class, alloc::string::String::from(key)));
            }
        }
        keys
    }
}
