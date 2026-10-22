//! The objects of one database that keep a role from being dropped: the
//! session's, each listed, or another's, counted.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, NonTableKind, OidClass};

use super::{Dep, is, names, object};

/// How a key shows in a dependency line: bare when its schema is on the
/// search path, as PostgreSQL names an object the path reaches.
fn shown(cat: &Catalog, key: &str) -> String {
    let (schema, name) = spg_sql::namespace::split_key(key);
    if schema.is_empty() || cat.effective_search_path().iter().any(|s| s == schema) {
        return String::from(name);
    }
    alloc::format!("{schema}.{name}")
}

/// What `role` owns or holds privileges on in the database `cat` is in.
pub(super) fn dependencies(cat: &Catalog, role: &str, out: &mut Vec<Dep>) {
    for key in (cat.table_names().into_iter()).filter(|k| cat.in_current_database(k)) {
        let Some(t) = cat.get(&key) else {
            continue;
        };
        let oid = crate::system_catalog::relation_oid(cat, &key).unwrap_or(0);
        let kind = if cat.materialized_views().contains_key(&key) {
            "materialized view"
        } else {
            "table"
        };
        let sc = t.schema();
        let what = alloc::format!("{kind} {}", shown(cat, &key));
        object(
            out,
            oid,
            &what,
            is(sc.owner.as_deref(), role),
            names(sc.acl.as_deref(), role),
        );
        for c in sc.columns.iter().filter(|c| names(Some(&c.acl), role)) {
            let line = alloc::format!("privileges for column {} of {what}", c.name);
            out.push(((1, oid, 2), line));
        }
    }
    for (key, def) in (cat.sequences_all().iter()).filter(|(k, _)| cat.in_current_database(k)) {
        let oid = cat.oid_of(OidClass::Sequence, key).map_or(0, i64::from);
        let what = alloc::format!("sequence {}", shown(cat, key));
        object(
            out,
            oid,
            &what,
            is(def.owner.as_deref(), role),
            names(def.acl.as_deref(), role),
        );
    }
    let mut schemas: Vec<String> = alloc::vec![String::from("public")];
    schemas.extend(
        cat.user_schemas()
            .iter()
            .filter(|s| *s != "public")
            .cloned(),
    );
    for s in &schemas {
        let oid = crate::system_catalog::builtin_schema_oid(s)
            .map(i64::from)
            .or_else(|| cat.schema_oid(s).map(i64::from))
            .unwrap_or(0);
        let what = alloc::format!("schema {s}");
        object(
            out,
            oid,
            &what,
            is(cat.schema_owner(s), role),
            names(cat.schema_acl_of(s), role),
        );
    }
    for (key, f) in cat.functions_here() {
        let oid = cat.oid_of(OidClass::Function, key).map_or(0, i64::from);
        let args = key
            .split_once('(')
            .map_or("()", |(_, a)| a)
            .trim_end_matches(')');
        let what = alloc::format!(
            "function {}({})",
            shown(cat, &f.name),
            args.replace(',', ", ")
        );
        object(
            out,
            oid,
            &what,
            is(f.owner.as_deref(), role),
            names(f.acl.as_deref(), role),
        );
    }
    for a in cat.aggregates() {
        let oid = cat.oid_of(OidClass::Function, &a.key());
        let what = alloc::format!(
            "function {}({})",
            shown(cat, &a.name),
            crate::system_catalog::canonical_arg_types(&a.args_repr)
        );
        let acl = oid.and_then(|o| cat.object_acl_of(b'a', o));
        let owner = is(a.owner.as_deref(), role);
        object(
            out,
            oid.map_or(0, i64::from),
            &what,
            owner,
            names(acl, role),
        );
    }
    let types = cat
        .enum_types()
        .keys()
        .map(|k| (k, NonTableKind::EnumType))
        .chain(
            cat.composite_types()
                .keys()
                .map(|k| (k, NonTableKind::CompositeType)),
        )
        .chain(
            cat.domain_types()
                .keys()
                .map(|k| (k, NonTableKind::DomainType)),
        );
    for (key, kind) in types {
        let oid = cat.oid_of(OidClass::Type, key);
        let acl = oid.and_then(|o| cat.type_acl_of(o));
        let what = alloc::format!("type {}", shown(cat, key));
        let owner = is(cat.object_owner(kind, key), role);
        object(
            out,
            oid.map_or(0, i64::from),
            &what,
            owner,
            names(acl, role),
        );
    }
    for key in cat.views_here() {
        let oid = cat.oid_of(OidClass::View, key);
        let acl = oid.and_then(|o| cat.object_acl_of(b'v', o));
        let what = alloc::format!("view {}", shown(cat, key));
        let owner = is(cat.object_owner(NonTableKind::View, key), role);
        object(
            out,
            oid.map_or(0, i64::from),
            &what,
            owner,
            names(acl, role),
        );
        let Some(o) = oid else {
            continue;
        };
        let cols = crate::describe::describe_view_key_columns(cat, key);
        for (i, c) in cols.iter().enumerate() {
            let attnum = u16::try_from(i + 1).unwrap_or(u16::MAX);
            if names(Some(cat.view_column_acl_of(o, attnum)), role) {
                let line = alloc::format!("privileges for column {} of {what}", c.name);
                out.push(((1, i64::from(o), 2), line));
            }
        }
    }
    for (i, (key, acl)) in cat.default_acls().iter().enumerate() {
        let (owner, schema, kind) = key;
        let owns = owner.eq_ignore_ascii_case(role);
        if !owns && !names(Some(acl), role) {
            continue;
        }
        let objects = match kind {
            b'S' => "sequences",
            b'f' => "functions",
            b'T' => "types",
            b'n' => "schemas",
            _ => "relations",
        };
        let how = if owns { "owner of" } else { "privileges for" };
        let mut line =
            alloc::format!("{how} default privileges on new {objects} belonging to role {owner}");
        if !schema.is_empty() {
            line.push_str(&alloc::format!(" in schema {schema}"));
        }
        let oid = cat
            .default_acl_oid(key)
            .map_or(i64::MAX - 1000 + i as i64, i64::from);
        out.push(((1, oid, 0), line));
    }
    for (kind, oid, acl) in cat.builtin_acls_here() {
        let what = match kind {
            b'f' => crate::system_catalog::builtin_signature(oid)
                .map(|s| alloc::format!("function {s}")),
            b'L' => (["internal", "c", "sql", "plpgsql"].into_iter())
                .find(|l| crate::languages::language_oid(l).is_ok_and(|o| o == oid))
                .map(|l| alloc::format!("language {l}")),
            _ => crate::conversions::regtype_oid_to_name(i64::from(oid))
                .map(|t| alloc::format!("type {t}")),
        };
        if let Some(what) = what {
            object(out, i64::from(oid), &what, false, names(Some(acl), role));
        }
    }
    for (oid, _) in cat.large_objects() {
        let key = cat.large_object_owner_key(oid);
        let owns = is(cat.object_owner(NonTableKind::LargeObject, &key), role);
        let what = alloc::format!("large object {oid}");
        object(
            out,
            i64::from(oid),
            &what,
            owns,
            names(cat.object_acl_of(b'l', oid), role),
        );
    }
    for name in (cat.extensions().keys()).filter(|e| is(cat.extension_owner(e), role)) {
        let oid = cat.extension_oid(name).map_or(0, i64::from);
        object(out, oid, &alloc::format!("extension {name}"), true, false);
    }
    for p in cat.publications() {
        let name = &p.name;
        if is(cat.publication_owner(name), role) {
            object(
                out,
                i64::MAX - 2000,
                &alloc::format!("publication {name}"),
                true,
                false,
            );
        }
    }
}
