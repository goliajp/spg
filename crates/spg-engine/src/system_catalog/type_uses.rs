//! The pg_depend edges from a function or a table column to each type it
//! uses that is not built in (`n`), as PostgreSQL 18.6 records them. A
//! table's row type is one: `pg_dump` writes functions ahead of tables
//! unless an edge says otherwise, so a function taking or returning a row
//! type is restored only after its table.

use super::*;

/// Built-in objects are numbered below this, and are pinned: nothing
/// records a dependency on them.
const FIRST_NORMAL_OID: i64 = 16384;

pub(super) fn type_use_dependencies(
    cat: &Catalog,
) -> Vec<((i64, i64, i32), (i64, i64, i32), &'static str)> {
    // a row type is internal to its relation, which is how pg_dump turns
    // a dependency on the type into one on the table or view; its array
    // type is internal to it
    let mut out = Vec::new();
    for (key, rel, ty) in row_types::row_types(cat) {
        out.push(((1247, ty, 0), (1259, rel, 0), "i"));
        if let Some(arr) = cat.array_type_oid(&key) {
            out.push(((1247, i64::from(arr), 0), (1247, ty, 0), "i"));
        }
    }
    for (key, def) in cat.functions_here() {
        let proc = function_oids::function_oid_of_key(cat, key);
        let mut used: Vec<i64> = proc_args::every_type_oid(cat, &def.args_repr)
            .into_iter()
            .map(i64::from)
            .chain([function_oids::declared_return_oid(cat, &def.returns)])
            .filter(|o| *o >= FIRST_NORMAL_OID)
            .collect();
        used.sort_unstable();
        used.dedup();
        out.extend(
            used.into_iter()
                .map(|t| ((1255, proc, 0), (1247, t, 0), "n")),
        );
    }
    for key in cat.visible_relation_keys() {
        let (Some(t), Some(rel)) = (cat.get_by_key(&key), relation_oids::relation_oid(cat, &key))
        else {
            continue;
        };
        let schema = t.schema();
        for (pos, col) in schema.columns.iter().enumerate() {
            let ty = attr_type_oid(cat, col);
            if ty >= FIRST_NORMAL_OID {
                let attnum = i32::from(schema.attnum_of(pos));
                out.push(((1259, rel, attnum), (1247, ty, 0), "n"));
            }
        }
    }
    out
}
