//! pg_depend's edges to columns, as PostgreSQL 18 records them, which is
//! how `ALTER COLUMN … TYPE` and `DROP COLUMN` find what a column carries:
//! a constraint on each column of its key ('a'), a CHECK also on each
//! column its predicate reads ('n'), a foreign key on the referenced
//! columns and their index ('n'); an index a constraint keeps on the
//! constraint ('i'), any other on its columns and the columns its
//! expressions and predicate read ('a'), and on the table when it has no
//! plain column; a generated column's expression on its own column ('i')
//! and the columns it reads ('n').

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
    let mut out: Vec<Dep> = Vec::new();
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
