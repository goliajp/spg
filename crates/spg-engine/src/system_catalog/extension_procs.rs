//! The functions pgvector 0.8.2 and hstore 1.8 bring, as their own catalog
//! lists them: name, argument types, result type, kind, volatility,
//! parallel safety, strictness and whether it returns a set. Listed in
//! `pg_proc` while the extension is installed, in the schema it went into,
//! as its members in `pg_depend` (so pg_dump leaves them to the extension);
//! one over a type SPG does not have (sparsevec, ghstore) is not listed.
//! Their oids are fixed, `FIRST_OID` on in the order below.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, Row, Value};

pub(crate) use super::extension_proc_list::{EXTENSION_PROCS, ExtensionProc};

const FIRST_OID: i64 = 960_000;
const PG_PROC: i64 = 1255;
const PG_EXTENSION: i64 = 3079;
/// `pg_language`'s oid for C.
const LANG_C: i64 = 13;

/// Each listed extension function: its oid, its entry, its schema's oid,
/// its argument list as written, and its input and result type oids.
struct Listed {
    oid: i64,
    entry: &'static ExtensionProc,
    schema: i64,
    args: String,
    inputs: Vec<u32>,
    result: i64,
}

fn listed(cat: &Catalog) -> Vec<Listed> {
    let mut out = Vec::new();
    for (i, entry) in EXTENSION_PROCS.iter().enumerate() {
        let Some(schema) = cat.extensions().get(entry.0) else {
            continue;
        };
        let args = alloc::format!("({})", entry.2.join(", "));
        let inputs =
            super::function_oids::declared_arg_oids(cat, &super::proc_args::input_repr(&args));
        let every = super::proc_args::every_type_oid(cat, &args);
        let result = super::function_oids::declared_return_oid(cat, entry.3);
        // a type SPG does not have leaves the function out
        if every.contains(&0) || result == 0 {
            continue;
        }
        out.push(Listed {
            oid: FIRST_OID + i64::try_from(i).unwrap_or(0),
            entry,
            schema: super::schema_oid(cat, schema),
            args,
            inputs,
            result,
        });
    }
    out
}

/// The `pg_proc` rows of the installed extensions' functions; `owner` is
/// an extension's owner's oid.
pub(super) fn push_rows(cat: &Catalog, owner: impl Fn(&str) -> i64, rows: &mut Vec<Row<'static>>) {
    for f in listed(cat) {
        let (ext, name, .., kind, volatile, parallel, strict, retset) = *f.entry;
        let (all_types, modes) = super::proc_args::all_types_and_modes(cat, &f.args);
        let char1 = |b: u8| Value::Char1(b);
        rows.push(Row::new(alloc::vec![
            Value::BigInt(f.oid),
            Value::text(String::from(name)),
            Value::BigInt(f.schema),
            Value::BigInt(owner(ext)),
            Value::BigInt(LANG_C),
            Value::Real(1.0),                               // procost
            Value::Real(if retset { 1000.0 } else { 0.0 }), // prorows
            Value::BigInt(0),                               // provariadic
            Value::RegProc(0, "-".into()),                  // prosupport
            char1(kind),
            Value::Bool(false), // prosecdef
            Value::Bool(false), // proleakproof
            Value::Bool(strict),
            Value::Bool(retset),
            char1(volatile),
            char1(parallel),
            Value::SmallInt(i16::try_from(f.inputs.len()).unwrap_or(i16::MAX)),
            Value::SmallInt(0), // pronargdefaults
            Value::BigInt(f.result),
            Value::OidVector(f.inputs),
            all_types,
            modes,
            super::proc_args::names(&f.args),
            Value::Null,                     // proargdefaults
            Value::Null,                     // protrftypes
            Value::text(String::from(name)), // prosrc, the symbol
            Value::text(alloc::format!("$libdir/{ext}")),
            Value::Null, // prosqlbody
            Value::Null, // proconfig
            Value::Null, // proacl: PUBLIC may EXECUTE
        ]));
    }
}

/// Each listed extension function's membership of its extension, as a
/// `pg_depend` row.
pub(super) fn depend_rows(cat: &Catalog, extension_oid: impl Fn(&str) -> i64) -> Vec<Row<'static>> {
    listed(cat)
        .into_iter()
        .map(|f| {
            Row::new(alloc::vec![
                Value::BigInt(PG_PROC),
                Value::BigInt(f.oid),
                Value::Int(0),
                Value::BigInt(PG_EXTENSION),
                Value::BigInt(extension_oid(f.entry.0)),
                Value::Int(0),
                Value::Char1(b'e'),
            ])
        })
        .collect()
}

/// The listed extension function with `oid`: its name, its argument list
/// as PostgreSQL prints it, its result type as written (`SETOF` for a set)
/// and its input type oids.
pub(crate) fn by_oid(cat: &Catalog, oid: i64) -> Option<(&'static str, String, String, Vec<u32>)> {
    let f = listed(cat).into_iter().find(|f| f.oid == oid)?;
    let (_, name, args, ret, .., retset) = *f.entry;
    let result = if retset {
        alloc::format!("SETOF {ret}")
    } else {
        String::from(ret)
    };
    Some((name, args.join(", "), result, f.inputs))
}

/// The oid of the listed extension function `name` taking `inputs`.
pub(crate) fn by_signature(cat: &Catalog, name: &str, inputs: &[i64]) -> Option<i64> {
    let takes = |f: &Listed| {
        f.inputs.len() == inputs.len()
            && f.inputs
                .iter()
                .zip(inputs)
                .all(|(a, b)| i64::from(*a) == *b)
    };
    listed(cat)
        .into_iter()
        .find(|f| f.entry.1 == name && takes(f))
        .map(|f| f.oid)
}

/// The oid of the installed extension type named `name` (`vector`,
/// `vector[]`, `public.vector`).
pub(crate) fn oid_by_name(cat: &Catalog, name: &str) -> Option<i64> {
    let lower = name.trim().to_ascii_lowercase();
    let (lower, array) = match lower.strip_suffix("[]") {
        Some(e) => (String::from(e), true),
        None => (lower, false),
    };
    let bare = lower.rsplit_once('.').map_or(lower.as_str(), |(_, b)| b);
    let (.., key, oid) = super::extension_types::installed(cat)
        .into_iter()
        .find(|(_, t, ..)| *t == bare)?;
    if array {
        return cat.array_type_oid(&key).map(i64::from);
    }
    Some(oid)
}

/// The name of the installed extension type, or its array, with `oid`.
pub(crate) fn name_by_oid(cat: &Catalog, oid: i64) -> Option<String> {
    super::extension_types::installed(cat)
        .into_iter()
        .find_map(|(_, t, key, o)| {
            if o == oid {
                return Some(String::from(t));
            }
            let array = cat.array_type_oid(&key).map(i64::from) == Some(oid);
            array.then(|| alloc::format!("{t}[]"))
        })
}

/// `regprocedure`'s text for the listed extension function with `oid`:
/// `name(type,type)`, `type_name` naming a built-in type.
pub(crate) fn signature_text(
    cat: &Catalog,
    oid: i64,
    type_name: impl Fn(i64) -> String,
) -> Option<String> {
    let (name, _, _, inputs) = by_oid(cat, oid)?;
    let shown =
        |a: &u32| name_by_oid(cat, i64::from(*a)).unwrap_or_else(|| type_name(i64::from(*a)));
    let args: Vec<String> = inputs.iter().map(shown).collect();
    Some(alloc::format!("{name}({})", args.join(",")))
}
