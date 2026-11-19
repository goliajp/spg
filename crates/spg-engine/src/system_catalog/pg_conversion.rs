//! `pg_conversion`: PostgreSQL's built-in encoding conversions, then the
//! ones `CREATE CONVERSION` made; and the functions behind the built-in
//! ones, which `pg_proc` and the `reg*` types know by name.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, ColumnSchema, DataType, OidClass, Row, Value};

use super::conversions::{BUILTIN_CONVERSIONS, Builtin, CONVERSION_PROCS};
use crate::encodings::{encoding_id, encoding_name};
use crate::role_directory::RoleDirectory;

/// What every conversion function takes.
const CONVERSION_ARGTYPES: &[u32] = &[23, 23, 2275, 2281, 23, 16];

/// The conversion functions as `builtin_routines` lists them; each
/// returns `integer`.
pub(crate) fn conversion_routines()
-> impl Iterator<Item = (i64, &'static str, &'static str, &'static [u32])> {
    (CONVERSION_PROCS.iter()).map(|(oid, name, _)| (*oid, *name, "f", CONVERSION_ARGTYPES))
}

/// Every built-in function as `(oid, name)`: the ones SPG performs, the
/// conversion functions, then the selectivity estimators.
pub(crate) fn builtin_procs() -> impl Iterator<Item = (i64, &'static str)> {
    super::PG_PROC_FUNCS
        .iter()
        .map(|(oid, name, ..)| (*oid, *name))
        .chain(CONVERSION_PROCS.iter().map(|(oid, name, _)| (*oid, *name)))
        .chain(super::selectivity_procs::FUNCS.iter().map(|f| (f.0, f.1)))
        .chain(super::ri_triggers::FUNCS.iter().map(|f| (f.0, f.1)))
        .chain(super::unique_triggers::FUNCS.iter().map(|f| (f.0, f.1)))
        .chain(super::implemented_procs::FUNCS.iter().map(|f| (f.0, f.1)))
}

/// A built-in function's argument types.
pub(crate) fn builtin_argtypes(oid: i64) -> Option<&'static [u32]> {
    super::proc_argtypes::proc_argtypes(oid).or_else(|| {
        CONVERSION_PROCS
            .iter()
            .any(|(o, ..)| *o == oid)
            .then_some(CONVERSION_ARGTYPES)
    })
}

/// The built-in conversion function `name`'s oid.
pub(crate) fn conversion_proc(name: &str) -> Option<i64> {
    BUILTIN_CONVERSIONS
        .iter()
        .find(|c| c.5 == name)
        .map(|c| c.4)
}

/// The encodings `CREATE CONVERSION` names, by their canonical names, once
/// they exist and the built-in `function` (always in `pg_catalog`) converts
/// between them; else PostgreSQL's words for why not. A function serving a
/// family of encodings fixes only one side, and names the family.
pub(crate) fn check_conversion(
    (schema, function, shown): (Option<&str>, &str, &str),
    source: &str,
    destination: &str,
) -> Result<(&'static str, &'static str), String> {
    let encoding = |which: &str, e: &str| {
        encoding_id(e).ok_or_else(|| format!("{which} encoding \"{e}\" does not exist"))
    };
    let (src, dst) = (
        encoding("source", source)?,
        encoding("destination", destination)?,
    );
    if src == 0 || dst == 0 {
        return Err(String::from(
            "encoding conversion to or from \"SQL_ASCII\" is not supported",
        ));
    }
    let pairs: Vec<(&str, &str)> = BUILTIN_CONVERSIONS
        .iter()
        .filter(|c| c.5 == function && schema.is_none_or(|s| s == "pg_catalog"))
        .map(|c| (c.2, c.3))
        .collect();
    let Some(&(from, to)) = pairs.first() else {
        return Err(format!(
            "function {shown}(integer, integer, cstring, internal, integer, boolean) does not exist"
        ));
    };
    let name = |id: i32| encoding_name(i64::from(id)).expect("an id encoding_id gave");
    let got = (name(src), name(dst));
    let fixed = [
        (
            "source",
            pairs.iter().all(|p| p.0 == from).then_some(from),
            got.0,
        ),
        (
            "destination",
            pairs.iter().all(|p| p.1 == to).then_some(to),
            got.1,
        ),
    ];
    for (which, expected, got) in fixed {
        if let Some(expected) = expected.filter(|e| *e != got) {
            return Err(format!(
                "expected {which} encoding \"{expected}\", but got \"{got}\""
            ));
        }
    }
    if !pairs.contains(&got) {
        let id = if fixed[0].1.is_some() { dst } else { src };
        let family = if function.contains("iso8859") {
            "ISO 8859"
        } else {
            "WIN"
        };
        return Err(format!(
            "unexpected encoding ID {id} for {family} character sets"
        ));
    }
    Ok(got)
}

/// A built-in conversion by name, unless a superuser took it over.
pub(crate) fn builtin_conversion(cat: &Catalog, name: &str) -> Option<&'static Builtin> {
    BUILTIN_CONVERSIONS
        .iter()
        .find(|c| c.1 == name && !hidden(cat, c.0))
}

fn hidden(cat: &Catalog, oid: i64) -> bool {
    cat.builtin_hidden(
        OidClass::Conversion,
        u32::try_from(oid).expect("a built-in oid"),
    )
}

/// Whether conversion `oid` is the one its bare name finds on the search
/// path; `None` when no conversion has that oid.
pub(crate) fn conversion_is_visible(cat: &Catalog, oid: i64) -> Option<bool> {
    if BUILTIN_CONVERSIONS
        .iter()
        .any(|c| c.0 == oid && !hidden(cat, oid))
    {
        return Some(true);
    }
    let def = cat
        .conversions()
        .find(|c| cat.oid_of(OidClass::Conversion, &c.key).map(i64::from) == Some(oid))?;
    let bare = spg_sql::namespace::bare_of(&def.key);
    if builtin_conversion(cat, bare).is_some() {
        return Some(false);
    }
    let mut path = cat.effective_search_path();
    // `pg_catalog` is searched first unless the path places it
    if !path.iter().any(|s| s == "pg_catalog") {
        path.insert(0, String::from("pg_catalog"));
    }
    let first = path.iter().find(|s| {
        cat.conversions()
            .any(|c| spg_sql::namespace::split_key(&c.key) == (s.as_str(), bare))
    });
    Some(first.is_some_and(|s| *s == spg_sql::namespace::schema_of(&def.key)))
}

/// The built-in conversions' `pg_description` rows, but for one a
/// `COMMENT ON` replaced.
pub(crate) fn description_rows(cat: &Catalog) -> impl Iterator<Item = Row<'static>> {
    BUILTIN_CONVERSIONS.iter().filter_map(|c| {
        let target = spg_storage::CommentTarget::Object {
            class: spg_storage::PG_CONVERSION,
            oid: u32::try_from(c.0).expect("a built-in oid"),
        };
        if cat.comments().contains_key(&target) {
            return None;
        }
        Some(Row::new(alloc::vec![
            Value::Int(i32::try_from(c.0).expect("a built-in oid")),
            Value::Int(2607),
            Value::Int(0),
            Value::text(c.7),
        ]))
    })
}

/// `pg_proc` rows for the conversion functions, in its column order.
pub(crate) fn proc_rows() -> impl Iterator<Item = Row<'static>> {
    CONVERSION_PROCS.iter().map(|(oid, name, library)| {
        let ch = |c: char| Value::Char1(c as u8);
        Row::new(alloc::vec![
            Value::BigInt(*oid),
            Value::text(*name),
            Value::BigInt(11),
            Value::BigInt(10),
            Value::BigInt(13), // prolang: c
            Value::Real(1.0),
            Value::Real(0.0),
            Value::BigInt(0),
            Value::RegProc(0, "-".into()),
            ch('f'),
            Value::Bool(false),
            Value::Bool(false),
            Value::Bool(true),
            Value::Bool(false),
            ch('i'),
            ch('s'),
            Value::SmallInt(6),
            Value::SmallInt(0),
            Value::BigInt(23),
            Value::OidVector(CONVERSION_ARGTYPES.to_vec()),
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null,
            Value::text(*name),
            Value::text(*library),
            Value::Null,
            Value::Null,
            Value::Null,
        ])
    })
}

fn row(
    oid: i64,
    name: String,
    (namespace, owner): (i64, i64),
    (source, destination): (&str, &str),
    (proc_oid, proc): (i64, &str),
    is_default: bool,
) -> Row<'static> {
    let encoding = |e: &str| Value::Int(encoding_id(e).unwrap_or(-1));
    Row::new(alloc::vec![
        Value::BigInt(oid),
        Value::text(name),
        Value::BigInt(namespace),
        Value::BigInt(owner),
        encoding(source),
        encoding(destination),
        Value::RegProc(proc_oid, proc.into()),
        Value::Bool(is_default),
    ])
}

pub(crate) fn synth_pg_conversion(
    cat: &Catalog,
    roles: &RoleDirectory,
) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    let schema = alloc::vec![
        ColumnSchema::new("oid", DataType::Oid, false),
        ColumnSchema::new("conname", DataType::Name, false),
        ColumnSchema::new("connamespace", DataType::Oid, false),
        ColumnSchema::new("conowner", DataType::Oid, false),
        ColumnSchema::new("conforencoding", DataType::Int, false),
        ColumnSchema::new("contoencoding", DataType::Int, false),
        ColumnSchema::new("conproc", DataType::RegProc, false),
        ColumnSchema::new("condefault", DataType::Bool, false),
    ];
    let mut rows: Vec<Row<'static>> = BUILTIN_CONVERSIONS
        .iter()
        .filter(|c| !hidden(cat, c.0))
        .map(|&(oid, name, from, to, proc_oid, proc, is_default, _)| {
            row(
                oid,
                name.into(),
                (11, 10),
                (from, to),
                (proc_oid, proc),
                is_default,
            )
        })
        .collect();
    for def in cat.conversions() {
        let oid = cat
            .oid_of(OidClass::Conversion, &def.key)
            .map_or(0, i64::from);
        let proc_oid = conversion_proc(&def.function).unwrap_or(0);
        rows.push(row(
            oid,
            spg_sql::namespace::bare_of(&def.key).into(),
            (
                super::namespace_oid_for_relname(cat, &def.key),
                roles.owner_oid(def.owner.as_deref()),
            ),
            (&def.source, &def.destination),
            (proc_oid, &def.function),
            def.is_default,
        ));
    }
    (schema, rows)
}
