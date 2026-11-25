//! What a `pg_type` row of a type that is not built in takes from what the
//! type is made of. An enum reads and writes through the enum functions and
//! a row type through the record ones; a domain is read through
//! `domain_in` / `domain_recv` and otherwise is its base type: its
//! category, layout, output functions and analyser, and its collation when
//! it declares none. PostgreSQL 18.6 fills these the same way.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, Row, Value};

/// The functions these rows name that no built-in type does, as PostgreSQL
/// 18.6's `pg_proc` lists them: `(oid, proname, prokind, pronargs, prorettype)`.
pub(super) const FUNCS: &[(i64, &str, &str, i32, i64)] = &[
    (2597, "domain_in", "f", 3, 2276),
    (2598, "domain_recv", "f", 3, 2276),
    (3506, "enum_in", "f", 2, 3500),
    (3507, "enum_out", "f", 1, 2275),
    (3532, "enum_recv", "f", 2, 3500),
    (3533, "enum_send", "f", 1, 17),
];

const ARGTYPES: &[(i64, &[u32])] = &[
    (2597, &[2275, 26, 23]),
    (2598, &[2281, 26, 23]),
    (3506, &[2275, 26]),
    (3507, &[3500]),
    (3532, &[2281, 26]),
    (3533, &[3500]),
];

pub(super) fn argtypes(oid: i64) -> Option<&'static [u32]> {
    ARGTYPES.iter().find(|(o, _)| *o == oid).map(|(_, a)| *a)
}

fn proc(oid: i64, name: &str) -> Value<'static> {
    Value::RegProc(oid, name.into())
}

/// Fill the rows the type table left without I/O functions.
pub(super) fn complete(schema: &[ColumnSchema], rows: &mut [Row<'static>]) {
    let col = |name: &str| {
        (schema.iter())
            .position(|c| c.name == name)
            .expect("pg_type declares the column")
    };
    let (typtype, typinput, typreceive) = (col("typtype"), col("typinput"), col("typreceive"));
    let io = [typinput, col("typoutput"), typreceive, col("typsend")];
    let unfilled = |r: &Row<'_>| matches!(r.values[typinput], Value::RegProc(0, _));
    for r in rows.iter_mut().filter(|r| unfilled(r)) {
        let procs = match r.values[typtype] {
            Value::Char1(b'e') => [
                (3506, "enum_in"),
                (3507, "enum_out"),
                (3532, "enum_recv"),
                (3533, "enum_send"),
            ],
            Value::Char1(b'c') => [
                (2290, "record_in"),
                (2291, "record_out"),
                (2402, "record_recv"),
                (2403, "record_send"),
            ],
            _ => continue,
        };
        for (slot, (oid, name)) in io.iter().zip(procs) {
            r.values[*slot] = proc(oid, name);
        }
    }
    domains(rows, &col, &unfilled);
}

/// Each domain from its base type's row, a domain over a domain once that one is filled.
fn domains(
    rows: &mut [Row<'static>],
    col: &dyn Fn(&str) -> usize,
    unfilled: &dyn Fn(&Row<'_>) -> bool,
) {
    let (oid, typtype, typbasetype) = (col("oid"), col("typtype"), col("typbasetype"));
    let (typcollation, typndims, typelem) = (col("typcollation"), col("typndims"), col("typelem"));
    let copied: Vec<usize> = [
        "typlen",
        "typbyval",
        "typcategory",
        "typoutput",
        "typsend",
        "typanalyze",
        "typalign",
        "typstorage",
    ]
    .into_iter()
    .map(col)
    .collect();
    let index: BTreeMap<i64, usize> = (rows.iter().enumerate())
        .filter_map(|(i, r)| match r.values[oid] {
            Value::BigInt(o) => Some((o, i)),
            _ => None,
        })
        .collect();
    let is_domain = |r: &Row<'_>| r.values[typtype] == Value::Char1(b'd');
    loop {
        let mut filled = false;
        for i in 0..rows.len() {
            if !is_domain(&rows[i]) || !unfilled(&rows[i]) {
                continue;
            }
            let Value::BigInt(b) = rows[i].values[typbasetype] else {
                continue;
            };
            let Some(&base) = index.get(&b) else {
                continue;
            };
            if is_domain(&rows[base]) && unfilled(&rows[base]) {
                continue;
            }
            let base = rows[base].clone();
            let r = &mut rows[i];
            for &c in &copied {
                r.values[c] = base.values[c].clone();
            }
            r.values[col("typinput")] = proc(2597, "domain_in");
            r.values[col("typreceive")] = proc(2598, "domain_recv");
            if r.values[typcollation] == Value::BigInt(0) {
                r.values[typcollation] = base.values[typcollation].clone();
            }
            // declared over an array: its dimensions are the domain's
            let array = base.values[col("typcategory")] == Value::Char1(b'A')
                && !is_domain(&base)
                && base.values[typelem] != Value::BigInt(0);
            if array {
                r.values[typndims] = Value::Int(1);
            }
            filled = true;
        }
        if !filled {
            return;
        }
    }
}
