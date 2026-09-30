//! `pg_conversion`: PostgreSQL's built-in encoding conversions, then the
//! ones `CREATE CONVERSION` made; and the functions behind the built-in
//! ones, which `pg_proc` and the `reg*` types know by name.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, ColumnSchema, DataType, OidClass, Row, Value};

use super::conversions::{BUILTIN_CONVERSIONS, CONVERSION_PROCS};
use crate::encodings::encoding_id;
use crate::role_directory::RoleDirectory;

/// What every conversion function takes.
const CONVERSION_ARGTYPES: &[u32] = &[23, 23, 2275, 2281, 23, 16];

/// Every built-in function as `(oid, name)`: the ones SPG performs, then
/// the conversion functions.
pub(crate) fn builtin_procs() -> impl Iterator<Item = (i64, &'static str)> {
    super::PG_PROC_FUNCS
        .iter()
        .map(|(oid, name, ..)| (*oid, *name))
        .chain(CONVERSION_PROCS.iter().map(|(oid, name, _)| (*oid, *name)))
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

/// The built-in conversion function `name`: its oid and the encodings it
/// converts from and to.
pub(crate) fn conversion_proc(name: &str) -> Option<(i64, &'static str, &'static str)> {
    BUILTIN_CONVERSIONS
        .iter()
        .find(|c| c.5 == name)
        .map(|c| (c.4, c.2, c.3))
}

/// A built-in conversion by name: its oid and name.
pub(crate) fn builtin_conversion(name: &str) -> Option<(i64, &'static str)> {
    BUILTIN_CONVERSIONS
        .iter()
        .find(|c| c.1 == name)
        .map(|c| (c.0, c.1))
}

/// Whether conversion `oid` is the one its bare name finds on the search
/// path; `None` when no conversion has that oid.
pub(crate) fn conversion_is_visible(cat: &Catalog, oid: i64) -> Option<bool> {
    if BUILTIN_CONVERSIONS.iter().any(|c| c.0 == oid) {
        return Some(true);
    }
    let def = cat
        .conversions()
        .find(|c| cat.oid_of(OidClass::Conversion, &c.key).map(i64::from) == Some(oid))?;
    let bare = spg_sql::namespace::bare_of(&def.key);
    if builtin_conversion(bare).is_some() {
        return Some(false);
    }
    let mut path = cat.effective_search_path();
    if path.is_empty() {
        path.push(String::from(spg_sql::namespace::PUBLIC));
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
        let proc_oid = conversion_proc(&def.function).map_or(0, |(o, ..)| o);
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
