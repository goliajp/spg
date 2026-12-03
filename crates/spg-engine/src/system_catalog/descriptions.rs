//! `pg_catalog.pg_description`: the comments COMMENT ON wrote, and the
//! descriptions PostgreSQL 18.6 gives its built-in objects, which a
//! COMMENT replaces.

use alloc::vec::Vec;

use spg_storage::{Catalog, ColumnSchema, Row, Value};

use super::{builtin_descriptions, extension_oids, pg_conversion, pg_description_schema};
use crate::system_catalog::available_extensions::EXTENSION_COMMENTS;

pub(crate) fn synth_pg_description(cat: &Catalog) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    let cols = pg_description_schema();
    let mut rows: Vec<Row<'static>> = Vec::new();
    // a COMMENT replaces a built-in object's own; an empty one only hides it
    let mut own = alloc::collections::BTreeSet::new();
    for (target, text) in cat.comments().iter() {
        let Some((objoid, classoid, subid)) = crate::comment_on::description_row(cat, target)
        else {
            continue;
        };
        own.insert((classoid, objoid));
        if text.is_empty() {
            continue;
        }
        rows.push(Row::new(alloc::vec![
            Value::Int(i32::try_from(objoid).unwrap_or(0)),
            Value::Int(i32::try_from(classoid).unwrap_or(0)),
            Value::Int(subid),
            Value::text(text.clone()),
        ]));
    }
    let implemented = super::implemented_procs::DESCRIPTIONS
        .iter()
        .chain(super::variadic_procs::DESCRIPTIONS)
        .map(|(o, d)| (1255, *o, *d));
    let builtin = builtin_descriptions::BUILTIN_DESCRIPTIONS
        .iter()
        .copied()
        .chain(implemented);
    rows.extend(
        builtin
            .filter(|(c, o, _)| !own.contains(&(*c, *o)))
            .map(|(c, o, d)| {
                let int = |n: u32| Value::Int(i32::try_from(n).unwrap_or(0));
                Row::new(alloc::vec![int(o), int(c), Value::Int(0), Value::text(d)])
            }),
    );
    rows.extend(pg_conversion::description_rows(cat));
    // an extension's comment, from its control file, which pg_dump writes back
    for (oid, name) in extension_oids(cat) {
        if let Some((_, text)) = EXTENSION_COMMENTS.iter().find(|(n, _)| *n == name) {
            rows.push(Row::new(alloc::vec![
                Value::Int(i32::try_from(oid).unwrap_or(0)),
                Value::Int(3079),
                Value::Int(0),
                Value::text(*text),
            ]));
        }
    }
    // the two schema comments every database starts with, unless replaced
    for (nsp, text) in [
        (11_i32, "system catalog schema"),
        (2200, "standard public schema"),
    ] {
        let own = spg_storage::CommentTarget::Object {
            class: spg_storage::PG_NAMESPACE,
            oid: nsp.unsigned_abs(),
        };
        if !cat.comments().contains_key(&own) {
            rows.push(Row::new(alloc::vec![
                Value::Int(nsp),
                Value::Int(2615),
                Value::Int(0),
                Value::text(text),
            ]));
        }
    }
    (cols, rows)
}

/// Whether PostgreSQL gives the built-in object `oid` of `class` a
/// description of its own.
pub(crate) fn has_builtin_description(class: u32, oid: u32) -> bool {
    let implemented = || {
        class == 1255
            && super::implemented_procs::DESCRIPTIONS
                .iter()
                .chain(super::variadic_procs::DESCRIPTIONS)
                .any(|(o, _)| *o == oid)
    };
    builtin_descriptions::BUILTIN_DESCRIPTIONS
        .binary_search_by(|(c, o, _)| (*c, *o).cmp(&(class, oid)))
        .is_ok()
        || implemented()
}
