//! What depends on a user function or on the table a trigger fires for, as
//! `pg_depend` has it on PostgreSQL 18.6: a column default (`pg_attrdef`),
//! a domain's DEFAULT (`pg_type`), a table's or a domain's CHECK
//! (`pg_constraint`) and an expression index (`pg_class`) on each function
//! it calls (`n`); a trigger on its function (`n`) and its table (`a`), or
//! an internal one on its constraint (`i`). A dump orders its objects by
//! these rows, so a domain whose CHECK calls a function comes after it. A
//! SQL-standard routine body on what it reads, calls and holds.

use super::*;

mod routine_bodies;

type Dependency = ((i64, i64, i32), (i64, i64, i32), &'static str);

const PG_CLASS: i64 = 1259;
const PG_PROC: i64 = 1255;
const PG_ATTRDEF: i64 = 2604;
const PG_CONSTRAINT: i64 = 2606;
const PG_TRIGGER: i64 = 2620;
const PG_TYPE: i64 = 1247;

fn column(schema: &[ColumnSchema], name: &str) -> usize {
    (schema.iter().position(|c| c.name == name)).expect("a column the catalog defines")
}

fn oid(v: &Value<'_>) -> i64 {
    match v {
        Value::BigInt(n) => *n,
        Value::Int(n) => i64::from(*n),
        _ => 0,
    }
}

/// The user functions the stored expression `text` calls, its columns
/// typed by `cols`, by the oid `pg_proc` gives them: bound as the stored
/// text binds them, whatever the reader's search path.
fn calls(cat: &Catalog, text: &str, cols: &[ColumnSchema]) -> Vec<i64> {
    let Ok(mut e) = spg_sql::parser::parse_expression(text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let _ = e.for_each_node_mut::<()>(
        &mut |n| {
            if let Expr::FunctionCall { name, args, .. } = n {
                let called = crate::ddl::function_deps::stored_call_target(cat, name, args, cols);
                if let Some(k) = called.and_then(|d| function_key(cat, d)) {
                    out.push(function_oid_of_key(cat, k));
                }
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
    out.sort_unstable();
    out.dedup();
    out
}

fn function_key<'c>(cat: &'c Catalog, d: &spg_storage::FunctionDef) -> Option<&'c String> {
    (cat.functions().iter()).find_map(|(k, f)| core::ptr::eq(f, d).then_some(k))
}

/// The default or stored generation expression of column `adnum` of table
/// `relid` as it is stored: `adbin` writes it for the reader's path, where a
/// bare name means another schema's function than the one it was bound to.
fn stored_default(cat: &Catalog, relid: i64, adnum: i32) -> Option<String> {
    let key = relation_oids::relation_key_for_oid(cat, relid)?;
    let s = cat.get(&key)?.schema();
    let i = (0..s.columns.len()).find(|i| i32::from(s.attnum_of(*i)) == adnum)?;
    let c = &s.columns[i];
    c.default_text
        .clone()
        .or_else(|| c.generated_stored_expr.clone())
}

/// The columns of the table `oid`, or of a domain's `VALUE`.
fn columns_of(cat: &Catalog, relid: i64, typid: i64) -> Vec<ColumnSchema> {
    if relid != 0 {
        return (relation_oids::relation_key_for_oid(cat, relid))
            .and_then(|k| cat.get(&k).map(|t| t.schema().columns.clone()))
            .unwrap_or_default();
    }
    let domain = u32::try_from(typid)
        .ok()
        .and_then(|o| cat.object_for_oid(spg_storage::OidClass::Type, o))
        .and_then(|k| cat.domain_types().get(k));
    domain.map_or_else(Vec::new, |d| {
        alloc::vec![ColumnSchema::new("value", d.base_type, true)]
    })
}

pub(super) fn call_dependencies(cat: &Catalog) -> Vec<Dependency> {
    let mut out = Vec::new();
    for (row_oid, relid, adnum, shown) in attrdef::attrdef_rows(cat) {
        let text = stored_default(cat, relid, adnum).unwrap_or(shown);
        for f in calls(cat, &text, &columns_of(cat, relid, 0)) {
            out.push(((PG_ATTRDEF, row_oid, 0), (PG_PROC, f, 0), "n"));
        }
    }
    for (key, d) in cat.domain_types().iter() {
        let (Some(text), Some(typ)) = (&d.default, cat.oid_of(spg_storage::OidClass::Type, key))
        else {
            continue;
        };
        let value = [ColumnSchema::new("value", d.base_type, true)];
        for f in calls(cat, text, &value) {
            out.push(((PG_TYPE, i64::from(typ), 0), (PG_PROC, f, 0), "n"));
        }
    }
    let (schema, rows) = synth_pg_constraint(cat);
    let (o, bin) = (column(&schema, "oid"), column(&schema, "conbin"));
    let (rel, typ) = (column(&schema, "conrelid"), column(&schema, "contypid"));
    for r in &rows {
        if let Value::Text(text) = &r.values[bin] {
            let cols = columns_of(cat, oid(&r.values[rel]), oid(&r.values[typ]));
            for f in calls(cat, text, &cols) {
                out.push(((PG_CONSTRAINT, oid(&r.values[o]), 0), (PG_PROC, f, 0), "n"));
            }
        }
    }
    for i in indexes::catalog_indexes(cat) {
        let cols = cat
            .get(&i.table)
            .map(|t| t.schema().columns.clone())
            .unwrap_or_default();
        let exprs = (i.expression.iter())
            .chain(i.part_expressions.iter().flatten())
            .chain(i.partial_predicate.iter());
        let mut called: Vec<i64> = exprs.flat_map(|x| calls(cat, x, &cols)).collect();
        called.sort_unstable();
        called.dedup();
        for f in called {
            out.push(((PG_CLASS, i.oid, 0), (PG_PROC, f, 0), "n"));
        }
    }
    let (schema, rows) = synth_pg_trigger(cat);
    let at = |n: &str| column(&schema, n);
    let (o, rel, func, internal, con) = (
        at("oid"),
        at("tgrelid"),
        at("tgfoid"),
        at("tgisinternal"),
        at("tgconstraint"),
    );
    for r in &rows {
        let me = (PG_TRIGGER, oid(&r.values[o]), 0);
        if matches!(r.values[internal], Value::Bool(true)) {
            out.push((me, (PG_CONSTRAINT, oid(&r.values[con]), 0), "i"));
        } else {
            out.push((me, (PG_PROC, oid(&r.values[func]), 0), "n"));
            out.push((me, (PG_CLASS, oid(&r.values[rel]), 0), "a"));
        }
    }
    out.extend(routine_bodies::body_dependencies(cat));
    out
}

/// pg_depend's columns, without building a row: a column list for
/// `information_schema.columns` must not parse every routine body.
pub(super) fn pg_depend_schema() -> Vec<ColumnSchema> {
    alloc::vec![
        ColumnSchema::new("classid", DataType::Oid, false),
        ColumnSchema::new("objid", DataType::Oid, false),
        ColumnSchema::new("objsubid", DataType::Int, false),
        ColumnSchema::new("refclassid", DataType::Oid, false),
        ColumnSchema::new("refobjid", DataType::Oid, false),
        ColumnSchema::new("refobjsubid", DataType::Int, false),
        ColumnSchema::new("deptype", DataType::Char1, false),
    ]
}
