//! What keeps a role from being dropped: the objects it owns, and the ones
//! it holds privileges on.
//!
//! PostgreSQL 18.6, measured: `DROP ROLE` refuses (2BP01) and names every
//! one in the DETAIL, a line each — the database first, then the rest in
//! the order they were created — as `owner of table t`, `privileges for
//! sequence s`, `privileges for column a of table t`, `owner of default
//! privileges on new relations belonging to role r`. Anything left out
//! would keep an ACL entry or an owner naming a role that is gone. The
//! objects of another database are not named but counted, a line for each
//! database after the session's own (`4 objects in database r`).

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{AclItem, NonTableKind};

use crate::Engine;

mod local;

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
        for (oid, db) in crate::system_catalog::databases(self) {
            if is(self.database_owner(&db), role) {
                out.push(((0, oid, 0), alloc::format!("owner of database {db}")));
            }
        }
        local::dependencies(cat, role, &mut out);
        out.extend(self.dependencies_elsewhere(role));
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

    /// `N objects in database d` for each other database holding something
    /// of `role`'s, in the order their first such object was made.
    fn dependencies_elsewhere(&self, role: &str) -> Vec<Dep> {
        let cat = self.active_catalog();
        let here = cat.effective_database();
        let made = cat.created_databases().iter().cloned().map(Some);
        let mut out = Vec::new();
        for db in core::iter::once(None).chain(made).filter(|d| *d != here) {
            let mut there = cat.clone();
            there.follow_thread_names(false);
            there.set_database(db.clone());
            let mut deps = Vec::new();
            local::dependencies(&there, role, &mut deps);
            let Some(first) = deps.iter().map(|d| d.0.1).min() else {
                continue;
            };
            let n = deps.len();
            let s = if n == 1 { "" } else { "s" };
            let db = db.unwrap_or_else(|| String::from("postgres"));
            out.push((
                (3, first, 0),
                alloc::format!("{n} object{s} in database {db}"),
            ));
        }
        out
    }
}
