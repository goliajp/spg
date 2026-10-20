//! What keeps a role from being dropped: the objects it owns, and the ones
//! it holds privileges on.
//!
//! PostgreSQL 18.6, measured: `DROP ROLE` refuses (2BP01) and names every
//! one in the DETAIL, a line each — the database first, then the rest in
//! the order they were created — as `owner of table t`, `privileges for
//! sequence s`, `privileges for column a of table t`, `owner of default
//! privileges on new relations belonging to role r`. Anything left out
//! would keep an ACL entry or an owner naming a role that is gone.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::namespace::display_key;
use spg_storage::{AclItem, NonTableKind, OidClass};

use crate::Engine;

/// One dependency: where it sorts, and its DETAIL line.
type Dep = ((u8, i64, u8), String);

fn names(acl: Option<&[AclItem]>, role: &str) -> bool {
    acl.is_some_and(|a| a.iter().any(|i| i.grantee.eq_ignore_ascii_case(role)))
}

fn is(owner: Option<&str>, role: &str) -> bool {
    owner.is_some_and(|o| o.eq_ignore_ascii_case(role))
}

/// `owner of …` and `privileges for …` for one object.
fn object(out: &mut Vec<Dep>, oid: i64, what: &str, owner: bool, acl: bool) {
    if owner {
        out.push(((1, oid, 0), alloc::format!("owner of {what}")));
    }
    // an owner's own entry in the list is no dependency of its own
    if acl && !owner {
        out.push(((1, oid, 1), alloc::format!("privileges for {what}")));
    }
}

impl Engine {
    /// The DETAIL lines that keep `role` from being dropped, in
    /// PostgreSQL's order; empty when nothing does.
    pub(crate) fn role_dependencies(&self, role: &str) -> Vec<String> {
        let cat = self.active_catalog();
        let mut out: Vec<Dep> = Vec::new();
        if names(cat.database_acl(), role) {
            let db = self
                .session_param("spg.database")
                .map_or_else(|| String::from("spg"), String::from);
            out.push(((0, 0, 0), alloc::format!("privileges for database {db}")));
        }
        for db in self.databases_granting(role) {
            let oid = crate::system_catalog::database_oid(self, &db).unwrap_or(0);
            out.push(((0, oid, 0), alloc::format!("privileges for database {db}")));
        }
        for key in cat.table_names() {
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
            let what = alloc::format!("{kind} {}", display_key(&key));
            object(
                &mut out,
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
        for (key, def) in cat.sequences_all() {
            let oid = cat.oid_of(OidClass::Sequence, key).map_or(0, i64::from);
            let what = alloc::format!("sequence {}", display_key(key));
            object(
                &mut out,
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
                .or_else(|| cat.oid_of(OidClass::Schema, s).map(i64::from))
                .unwrap_or(0);
            let what = alloc::format!("schema {s}");
            object(
                &mut out,
                oid,
                &what,
                is(cat.schema_owner(s), role),
                names(cat.schema_acl_of(s), role),
            );
        }
        for (key, f) in cat.functions() {
            let oid = cat.oid_of(OidClass::Function, key).map_or(0, i64::from);
            let args = key
                .split_once('(')
                .map_or("()", |(_, a)| a)
                .trim_end_matches(')');
            let what = alloc::format!(
                "function {}({})",
                display_key(&f.name),
                args.replace(',', ", ")
            );
            object(
                &mut out,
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
                display_key(&a.name),
                crate::system_catalog::canonical_arg_types(&a.args_repr)
            );
            let acl = oid.and_then(|o| cat.object_acl_of(b'a', o));
            let owner = is(a.owner.as_deref(), role);
            object(
                &mut out,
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
            let what = alloc::format!("type {}", display_key(key));
            let owner = is(cat.object_owner(kind, key), role);
            object(
                &mut out,
                oid.map_or(0, i64::from),
                &what,
                owner,
                names(acl, role),
            );
        }
        for key in cat.views_all().keys() {
            let oid = cat.oid_of(OidClass::View, key);
            let acl = oid.and_then(|o| cat.object_acl_of(b'v', o));
            let what = alloc::format!("view {}", display_key(key));
            let owner = is(cat.object_owner(NonTableKind::View, key), role);
            object(
                &mut out,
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
            let mut line = alloc::format!(
                "{how} default privileges on new {objects} belonging to role {owner}"
            );
            if !schema.is_empty() {
                line.push_str(&alloc::format!(" in schema {schema}"));
            }
            let oid = cat
                .default_acl_oid(key)
                .map_or(i64::MAX - 1000 + i as i64, i64::from);
            out.push(((1, oid, 0), line));
        }
        for oid in cat.large_objects().keys() {
            let key = alloc::format!("{oid}");
            let owns = is(cat.object_owner(NonTableKind::LargeObject, &key), role);
            let granted = names(cat.object_acl_of(b'l', *oid), role);
            object(
                &mut out,
                i64::from(*oid),
                &alloc::format!("large object {oid}"),
                owns,
                granted,
            );
        }
        for (oid, name, acl) in cat.parameter_acls() {
            if names(Some(acl), role) {
                let what = alloc::format!("parameter {name}");
                object(&mut out, i64::from(oid), &what, false, true);
            }
        }
        let owned = |kind, key: &String| is(cat.object_owner(kind, key), role);
        for name in cat
            .extensions()
            .keys()
            .filter(|k| owned(NonTableKind::Extension, k))
        {
            let oid = cat
                .oid_of(spg_storage::OidClass::Extension, name)
                .map_or(0, i64::from);
            object(
                &mut out,
                oid,
                &alloc::format!("extension {name}"),
                true,
                false,
            );
        }
        for p in self.publications() {
            let name = &p.name;
            if owned(NonTableKind::Publication, name) {
                object(
                    &mut out,
                    i64::MAX - 2000,
                    &alloc::format!("publication {name}"),
                    true,
                    false,
                );
            }
        }
        // a membership this role granted, of someone else in another role
        for (i, (m, r, g, _)) in self.effective_users().grants().enumerate() {
            if g.eq_ignore_ascii_case(role) && m != role && r != role {
                let line = alloc::format!("privileges for membership of role {m} in role {r}");
                out.push(((2, i as i64, 0), line));
            }
        }
        out.sort_by_key(|d| d.0);
        out.into_iter().map(|(_, line)| line).collect()
    }
}
