//! What depends on a user function or on the table a trigger fires for, as
//! `pg_depend` has it on PostgreSQL 18.6: a column default (`pg_attrdef`)
//! and a table's or a domain's CHECK (`pg_constraint`) on each function it
//! calls (`n`); a trigger on its function (`n`) and its table (`a`), or an
//! internal one on its constraint (`i`). A dump orders its objects by these
//! rows, so a domain whose CHECK calls a function comes after it. A
//! SQL-standard routine body on what it reads, calls and holds.

use super::*;

mod routine_bodies;

type Dependency = ((i64, i64, i32), (i64, i64, i32), &'static str);

const PG_CLASS: i64 = 1259;
const PG_PROC: i64 = 1255;
const PG_ATTRDEF: i64 = 2604;
const PG_CONSTRAINT: i64 = 2606;
const PG_TRIGGER: i64 = 2620;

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

/// The user functions the expression `text` calls, by the oid `pg_proc`
/// gives them: the overload taking as many arguments as the call passes.
fn calls(cat: &Catalog, text: &str) -> Vec<i64> {
    let Ok(mut e) = spg_sql::parser::parse_expression(text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let _ = e.for_each_node_mut::<()>(
        &mut |n| {
            if let Expr::FunctionCall { name, args, .. } = n {
                let defs = cat.functions_on_path(name);
                let called = (defs.iter()).find(|d| {
                    defs.len() == 1
                        || spg_storage::signature::identity_types(&d.args_repr).len() == args.len()
                });
                let key = called.and_then(|d| {
                    (cat.functions().iter()).find_map(|(k, f)| core::ptr::eq(f, *d).then_some(k))
                });
                if let Some(k) = key {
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

pub(super) fn call_dependencies(cat: &Catalog) -> Vec<Dependency> {
    let mut out = Vec::new();
    for (row_oid, _, _, text) in attrdef::attrdef_rows(cat) {
        for f in calls(cat, &text) {
            out.push(((PG_ATTRDEF, row_oid, 0), (PG_PROC, f, 0), "n"));
        }
    }
    let (schema, rows) = synth_pg_constraint(cat);
    let (o, bin) = (column(&schema, "oid"), column(&schema, "conbin"));
    for r in &rows {
        if let Value::Text(text) = &r.values[bin] {
            for f in calls(cat, text) {
                out.push(((PG_CONSTRAINT, oid(&r.values[o]), 0), (PG_PROC, f, 0), "n"));
            }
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
