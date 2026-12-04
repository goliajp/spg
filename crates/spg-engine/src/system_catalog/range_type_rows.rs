//! The catalog rows of the range types a user declares, as PostgreSQL 18.6
//! lists them: in `pg_type` the range type and its multirange, aligned as
//! the subtype is (their array types are made beside the other arrays), and
//! in `pg_range` one row for each.

use alloc::vec::Vec;

use spg_storage::{Catalog, ColumnSchema, OidClass, RangeTypeDef, Row, Value};

const RANGE_IO: [(i64, &str); 5] = [
    (3834, "range_in"),
    (3835, "range_out"),
    (3836, "range_recv"),
    (3837, "range_send"),
    (3916, "range_typanalyze"),
];

const MULTIRANGE_IO: [(i64, &str); 5] = [
    (4231, "multirange_in"),
    (4232, "multirange_out"),
    (4233, "multirange_recv"),
    (4234, "multirange_send"),
    (4242, "multirange_typanalyze"),
];

fn proc((oid, name): (i64, &str)) -> Value<'static> {
    Value::RegProc(oid, name.into())
}

/// `build(oid, typname, typlen, typtype, typcategory, typelem, typarray,
/// typsubscript)` makes a row's common part; `finish(row, key, range)`
/// places it in its schema and gives it the range type's owner.
pub(super) fn push_type_rows(
    cat: &Catalog,
    schema: &[ColumnSchema],
    rows: &mut Vec<Row<'static>>,
    build: &dyn Fn(i64, &str, i16, &str, &str, i64, i64, &str) -> Row<'static>,
    finish: &dyn Fn(Row<'static>, &str, &str) -> Row<'static>,
) {
    let col = |name: &str| {
        (schema.iter())
            .position(|c| c.name == name)
            .expect("pg_type declares the column")
    };
    let io = [
        "typinput",
        "typoutput",
        "typreceive",
        "typsend",
        "typanalyze",
    ]
    .map(col);
    for def in cat.range_types().values() {
        let sub = super::pg_type_oid(def.subtype);
        let double = super::user_types::layout_of_oid(cat, sub).2 == "d";
        for (key, typtype, procs) in [
            (&def.name, "r", RANGE_IO),
            (&def.multirange, "m", MULTIRANGE_IO),
        ] {
            let Some(oid) = cat.oid_of(OidClass::Type, key) else {
                continue;
            };
            let arr = cat.array_type_oid(key).map_or(0, i64::from);
            let mut r = build(i64::from(oid), key, -1, typtype, "R", 0, arr, "-");
            r.values[col("typalign")] = Value::Char1(if double { b'd' } else { b'i' });
            for (slot, p) in io.iter().zip(procs) {
                r.values[*slot] = proc(p);
            }
            rows.push(finish(r, key, &def.name));
        }
    }
}

/// The btree operator class a range type orders its subtype by: the one
/// it names, else the subtype's default; an enum's is anyenum's, a
/// record's record's.
fn subtype_opclass(def: &RangeTypeDef, sub: i64) -> i64 {
    let sub = match def.subtype_type {
        Some(_) if crate::ddl::range_type::is_record(def) => 2249,
        Some(_) => 3500,
        None => sub,
    };
    let named = |n: &str| {
        def.subtype_opclass
            .as_deref()
            .map_or(true, |o| o.eq_ignore_ascii_case(n))
    };
    (super::opclass_data::OPCLASSES.iter())
        .find(|(_, am, n, _, intype, default, _)| {
            *am == 403 && *intype == sub && named(n) && (def.subtype_opclass.is_some() || *default)
        })
        .map_or(0, |(oid, ..)| *oid)
}

/// The `pg_range` rows of the range types a user declares.
pub(super) fn pg_range_rows(cat: &Catalog) -> Vec<Row<'static>> {
    let type_oid = |key: &str| cat.oid_of(OidClass::Type, key).map_or(0, i64::from);
    let none = || proc((0, "-"));
    (cat.range_types().values())
        .map(|def| {
            let sub = (def.subtype_type.as_deref())
                .map_or_else(|| super::pg_type_oid(def.subtype), type_oid);
            let collatable = def.subtype_type.is_none()
                && super::pg_attr_collation_named(def.subtype, None) != 0;
            let collation = match (&def.collation, collatable) {
                (_, false) => 0,
                (declared, true) => {
                    super::pg_attr_collation_named(def.subtype, declared.as_deref())
                }
            };
            let diff = def.subtype_diff.as_deref().map_or_else(none, |f| {
                let listed = super::function_oids::listed_procs()
                    .find(|(_, n, _, nargs, _)| n.eq_ignore_ascii_case(f) && *nargs == 2);
                proc((listed.map_or(0, |(oid, ..)| *oid), f))
            });
            Row::new(alloc::vec![
                Value::BigInt(type_oid(&def.name)),
                Value::BigInt(sub),
                Value::BigInt(type_oid(&def.multirange)),
                Value::BigInt(collation),
                Value::BigInt(subtype_opclass(def, sub)),
                none(),
                diff,
            ])
        })
        .collect()
}
