//! The types an installed extension brings that SPG has built in: their
//! `pg_type` rows, their membership of the extension in `pg_depend` (which
//! keeps pg_dump from writing them out as user types), and their names
//! and oids for `format_type` and `regtype`. They are numbered when the
//! extension is created and forgotten when it is dropped.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_storage::{Catalog, ColumnSchema, DataType, OidClass, Row, Value};

/// Each extension, the types of it SPG implements, and their storage and
/// subscript handler as pgvector 0.8 and hstore 1.8 declare them.
const EXTENSION_TYPES: &[(&str, &str, u8, &str)] = &[
    ("vector", "vector", b'e', "-"),
    ("vector", "halfvec", b'e', "-"),
    ("hstore", "hstore", b'x', "hstore_subscript_handler"),
];

const PG_TYPE: i64 = 1247;
const PG_EXTENSION: i64 = 3079;

/// The keys of the types `extension`, installed in `schema`, brings.
pub(crate) fn type_keys(extension: &str, schema: &str) -> Vec<String> {
    EXTENSION_TYPES
        .iter()
        .filter(|(e, ..)| *e == extension)
        .map(|(_, t, ..)| spg_sql::namespace::qualified_key(schema, t))
        .collect()
}

/// Every installed extension type: (extension, type name, key, oid).
pub(super) fn installed(cat: &Catalog) -> Vec<(&'static str, &'static str, String, i64)> {
    let mut out = Vec::new();
    for (ext, ty, ..) in EXTENSION_TYPES {
        let Some(schema) = cat.extensions().get(ext) else {
            continue;
        };
        let key = spg_sql::namespace::qualified_key(schema, ty);
        if let Some(oid) = cat.oid_of(OidClass::Type, &key) {
            out.push((*ext, *ty, key, i64::from(oid)));
        }
    }
    out
}

/// The extension type a column of `ty` holds, by name.
pub(crate) const fn type_of(ty: DataType) -> Option<&'static str> {
    match ty {
        DataType::Vector {
            encoding: spg_storage::VecEncoding::F16,
            ..
        } => Some("halfvec"),
        DataType::Vector { .. } => Some("vector"),
        DataType::Hstore => Some("hstore"),
        _ => None,
    }
}

/// The extension that brings the type named `ty`.
pub(crate) fn extension_of(ty: &str) -> Option<&'static str> {
    EXTENSION_TYPES
        .iter()
        .find(|(_, t, ..)| *t == ty)
        .map(|(e, ..)| *e)
}

/// The oid of the extension type a column of `ty` holds, or of its array, when installed.
pub(crate) fn data_type_oid(cat: &Catalog, ty: DataType) -> Option<i64> {
    let (elem, array) = match ty {
        DataType::ElemArray(e) => (e.scalar(), true),
        other => (other, false),
    };
    let name = type_of(elem)?;
    let (.., key, oid) = installed(cat).into_iter().find(|(_, t, ..)| *t == name)?;
    if array {
        return cat.array_type_oid(&key).map(i64::from);
    }
    Some(oid)
}

/// An extension type's name as the search path needs it: bare where its
/// schema is on the path, else with it.
pub(crate) fn shown(cat: &Catalog, ty: &str) -> String {
    let ext = EXTENSION_TYPES
        .iter()
        .find(|(_, t, ..)| *t == ty)
        .map(|(e, ..)| *e);
    match ext.and_then(|e| cat.extensions().get(e)) {
        Some(schema) if !cat.schema_on_path(schema) => alloc::format!("{schema}.{ty}"),
        _ => String::from(ty),
    }
}

/// A type's name, an extension's as the search path needs it.
pub(crate) fn type_name_shown(cat: Option<&Catalog>, ty: &str) -> String {
    match cat {
        Some(cat) if extension_of(ty).is_some() => shown(cat, ty),
        _ => String::from(ty),
    }
}

/// A written name of an installed extension type (`vector`,
/// `public.vector`) as the search path needs it now.
pub(crate) fn shown_for_written(cat: &Catalog, written: &str) -> Option<String> {
    let lower = written.trim().to_ascii_lowercase();
    let (schema, bare) = match lower.rsplit_once('.') {
        Some((s, b)) => (Some(s), b),
        None => (None, lower.as_str()),
    };
    installed(cat)
        .into_iter()
        .find(|(e, t, ..)| {
            *t == bare && schema.is_none_or(|s| cat.extensions().get(e).is_some_and(|x| x == s))
        })
        .map(|(_, t, ..)| shown(cat, t))
}

/// The storage of an extension type's values, its `typstorage`.
pub(crate) fn storage_of(ty: &str) -> Option<&'static str> {
    EXTENSION_TYPES
        .iter()
        .find(|(_, t, ..)| *t == ty)
        .map(|(_, _, s, _)| if *s == b'e' { "e" } else { "x" })
}

/// The name an extension type's oid prints as (`vector`, or `vector[]` for
/// its array), with the type's own name for a modifier.
pub(crate) fn name_of_oid(cat: &Catalog, oid: i64) -> Option<(&'static str, bool)> {
    let array = u32::try_from(oid)
        .ok()
        .and_then(|o| cat.object_for_oid(OidClass::ArrayType, o));
    installed(cat).into_iter().find_map(|(_, ty, key, own)| {
        if own == oid {
            Some((ty, false))
        } else {
            (array == Some(key.as_str())).then_some((ty, true))
        }
    })
}

/// The oid a written type name reads as: `vector`, `_vector`, with or
/// without the extension's schema, a modifier (`vector(3)`) or `[]`.
pub(crate) fn oid_of_name(cat: &Catalog, written: &str) -> Option<i64> {
    let written = written.trim().to_ascii_lowercase();
    let (written, brackets) = match written.strip_suffix("[]") {
        Some(w) => (w.trim_end(), true),
        None => (written.as_str(), false),
    };
    let written = match written.strip_suffix(')').and_then(|w| w.rsplit_once('(')) {
        Some((w, _)) => w.trim_end(),
        None => written,
    };
    let (schema, bare) = match written.rsplit_once('.') {
        Some((s, b)) => (
            Some(s.trim_matches('"').to_string()),
            b.trim_matches('"').to_string(),
        ),
        None => (None, written.trim_matches('"').to_string()),
    };
    let (bare, array) = match bare.strip_prefix('_') {
        Some(b) if !brackets => (String::from(b), true),
        _ => (bare, brackets),
    };
    installed(cat).into_iter().find_map(|(ext, ty, key, oid)| {
        let ext_schema = cat.extensions().get(ext);
        let in_schema = match schema.as_deref() {
            Some(s) => ext_schema.is_some_and(|e| e == s),
            None => ext_schema.is_some_and(|e| cat.schema_on_path(e)),
        };
        if ty != bare || !in_schema {
            return None;
        }
        if array {
            cat.array_type_oid(&key).map(i64::from)
        } else {
            Some(oid)
        }
    })
}

/// The `pg_type` rows of the installed extension types, made from `text`'s
/// row as pgvector and hstore declare theirs; their array rows follow from
/// `typarray` as a user type's do.
pub(super) fn push_rows(
    cat: &Catalog,
    schema: &[ColumnSchema],
    owner: impl Fn(&str) -> i64,
    rows: &mut Vec<Row<'static>>,
) {
    let col = |name: &str| schema.iter().position(|c| c.name == name);
    let Some(oid_col) = col("oid") else {
        return;
    };
    let Some(template) = rows
        .iter()
        .find(|r| r.values[oid_col] == Value::BigInt(25))
        .cloned()
    else {
        return;
    };
    for (ext, ty, key, oid) in installed(cat) {
        let Some((_, _, storage, subscript)) = EXTENSION_TYPES.iter().find(|(e, ..)| *e == ext)
        else {
            continue;
        };
        let proc = |suffix: &str| Value::RegProc(0, alloc::format!("{ty}_{suffix}").into());
        let mut r = template.clone();
        for (name, v) in [
            ("oid", Value::BigInt(oid)),
            ("typname", Value::text(String::from(ty))),
            (
                "typnamespace",
                Value::BigInt(super::schema_oid(cat, &cat.extensions()[ext])),
            ),
            ("typowner", Value::BigInt(owner(ext))),
            ("typcategory", Value::Char1(b'U')),
            ("typispreferred", Value::Bool(false)),
            (
                "typsubscript",
                Value::RegProc(0, String::from(*subscript).into()),
            ),
            (
                "typarray",
                Value::BigInt(cat.array_type_oid(&key).map_or(0, i64::from)),
            ),
            ("typinput", proc("in")),
            ("typoutput", proc("out")),
            ("typreceive", proc("recv")),
            ("typsend", proc("send")),
            (
                "typmodin",
                if takes_dimensions(ty) {
                    proc("typmod_in")
                } else {
                    Value::RegProc(0, "-".into())
                },
            ),
            ("typstorage", Value::Char1(*storage)),
            ("typcollation", Value::BigInt(0)),
        ] {
            if let Some(i) = col(name) {
                r.values[i] = v;
            }
        }
        rows.push(r);
    }
}

/// Whether the type takes a dimension count, as `vector(3)`.
pub(crate) fn takes_dimensions(ty: &str) -> bool {
    matches!(ty, "vector" | "halfvec")
}

/// The array row of a type with dimensions takes its element's modifier input, as pgvector's.
pub(super) fn fix_array_rows(cat: &Catalog, schema: &[ColumnSchema], rows: &mut [Row<'static>]) {
    let col = |name: &str| schema.iter().position(|c| c.name == name);
    let (Some(oid_col), Some(modin)) = (col("oid"), col("typmodin")) else {
        return;
    };
    for (_, ty, key, _) in installed(cat)
        .into_iter()
        .filter(|(_, t, ..)| takes_dimensions(t))
    {
        let Some(arr) = cat.array_type_oid(&key).map(i64::from) else {
            continue;
        };
        for r in rows
            .iter_mut()
            .filter(|r| r.values[oid_col] == Value::BigInt(arr))
        {
            r.values[modin] = Value::RegProc(0, alloc::format!("{ty}_typmod_in").into());
        }
    }
}

/// Each installed extension type's membership of its extension, and its
/// array type's dependence on it, as `pg_depend` rows.
pub(super) fn depend_rows(cat: &Catalog, extension_oid: impl Fn(&str) -> i64) -> Vec<Row<'static>> {
    let mut rows = Vec::new();
    for (ext, _, key, oid) in installed(cat) {
        let row = |objid: i64, refclass: i64, refobj: i64, deptype: u8| {
            Row::new(alloc::vec![
                Value::BigInt(PG_TYPE),
                Value::BigInt(objid),
                Value::Int(0),
                Value::BigInt(refclass),
                Value::BigInt(refobj),
                Value::Int(0),
                Value::Char1(deptype),
            ])
        };
        rows.push(row(oid, PG_EXTENSION, extension_oid(ext), b'e'));
        if let Some(arr) = cat.array_type_oid(&key) {
            rows.push(row(i64::from(arr), PG_TYPE, oid, b'i'));
        }
    }
    rows
}
