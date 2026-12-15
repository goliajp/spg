//! A view or materialized view binds the user collations its body names
//! when it is made, as PostgreSQL 18.6 binds them by oid: a bare name is
//! stored with the schema the path found it in, so a read or a REFRESH
//! under another path uses the same collation, and it is written back bare
//! wherever the path finds that same collation by its bare name. A
//! built-in's name is left as it is: pg_catalog is searched first.

use alloc::string::String;

use spg_sql::ast::{Cte, Expr, FromSlot, SelectStatement, TableRef};
use spg_sql::namespace::{bare_of, is_qualified, qualified_key, schema_of, written_key};
use spg_storage::Catalog;

use super::collations::{Found, builtin};
use super::dml_parts::each_dml_part;
use crate::{Engine, EngineError};

/// Each SELECT a WITH query holds, a data-modifying one's source query and
/// the subqueries of its FROM or USING included.
fn each_cte_select(ctes: &mut [Cte], f: &mut dyn FnMut(&mut SelectStatement)) {
    let f = core::cell::RefCell::new(f);
    let one = |q: &mut SelectStatement| each_select(q, &mut **f.borrow_mut());
    let below = |e: &mut Expr| {
        let _ = e.for_each_subquery_mut::<EngineError>(&mut |q| {
            one(q);
            Ok(())
        });
    };
    let mut table = |t: &mut TableRef| {
        let _ = t.try_for_each_slot_mut::<EngineError>(&mut |slot| {
            match slot {
                FromSlot::Select(q) => one(q),
                FromSlot::Expr(e) => below(e),
            }
            Ok(())
        });
    };
    each_dml_part(ctes, None, &mut |q| one(q), &mut table, &mut |e| below(e));
}

/// Each SELECT in `s`, `s` first, each possibly more than once.
fn each_select(s: &mut SelectStatement, f: &mut dyn FnMut(&mut SelectStatement)) {
    f(s);
    each_cte_select(&mut s.ctes, f);
    if let Some(from) = &mut s.from {
        let items =
            core::iter::once(&mut from.primary).chain(from.joins.iter_mut().map(|j| &mut j.table));
        for t in items {
            if let Some(q) = t.lateral_subquery.as_deref_mut() {
                each_select(q, f);
            }
        }
    }
    for (_, peer) in &mut s.unions {
        each_select(peer, f);
    }
    let _ = crate::substitute::walk_select_exprs_mut(s, &mut |e: &mut Expr| {
        e.for_each_subquery_mut(&mut |q| {
            each_select(q, f);
            Ok(())
        })
    });
}

/// Each collation name `s` writes: a COLLATE's and an ORDER BY key's.
fn each_name(s: &mut SelectStatement, f: &mut dyn FnMut(&mut String)) {
    each_select(s, &mut |q| {
        for o in &mut q.order_by {
            if let Some(c) = &mut o.collation {
                f(c);
            }
        }
        let _ = crate::substitute::walk_select_exprs_mut(q, &mut |e: &mut Expr| {
            e.for_each_node_mut::<EngineError>(
                &mut |n| {
                    if let Expr::Collate { collation, .. } = n {
                        f(collation);
                    }
                    Ok(())
                },
                &mut |_| Ok(()),
            )
        });
    });
}

impl Engine {
    /// A view body as it is stored: `*` expanded, and every relation,
    /// function, type, text search configuration and collation bound.
    pub(super) fn bind_view_body(&self, body: &mut SelectStatement) -> Result<(), EngineError> {
        self.expand_view_wildcards(body)?;
        crate::row_stars::expand_select(self.active_catalog(), body);
        crate::qualify::bind_relations(body, self.active_catalog());
        super::view_routines::bind_routines(body, self.active_catalog());
        self.bind_collations(body);
        self.bind_ts_configs(body);
        Ok(())
    }

    /// A materialized view's body as it is stored, as [`Self::bind_view_body`]:
    /// a REFRESH under another search path reads the relations the body
    /// named when it was made.
    /// `mysql_ctas` is a MySQL CREATE TABLE … SELECT's.
    pub(super) fn bind_matview_body(
        &self,
        body: &mut SelectStatement,
        mysql_ctas: bool,
    ) -> Result<(), EngineError> {
        self.expand_wildcards(body, mysql_ctas, &[])?;
        crate::row_stars::expand_select(self.active_catalog(), body);
        crate::qualify::bind_relations(body, self.active_catalog());
        self.bind_ts_configs(body);
        super::view_routines::bind_routines(body, self.active_catalog());
        self.bind_collations(body);
        Ok(())
    }

    /// Bind each bare name of a user collation in a body being stored.
    pub(crate) fn bind_collations(&self, s: &mut SelectStatement) {
        if self.sess().speaks_mysql {
            return;
        }
        each_name(s, &mut |c| self.bind_collation_name(c));
    }

    /// Bind `c` when it is the bare name of a user collation.
    pub(super) fn bind_collation_name(&self, c: &mut String) {
        if is_qualified(c) {
            return;
        }
        if let Ok(Some(Found::User(key))) = self.find_collation(c) {
            *c = written_key(&key);
        }
    }
}

/// The key of the user collation `bare` names on `cat`'s search path.
pub(crate) fn reached(cat: &Catalog, bare: &str) -> Option<String> {
    if builtin(bare).is_some() {
        return None;
    }
    let path = cat.effective_search_path();
    (path.iter().filter(|s| cat.schema_exists(s)))
        .map(|s| in_database(cat, &qualified_key(s, bare)))
        .find(|k| cat.collation(k).is_some())
}

fn in_database(cat: &Catalog, key: &str) -> String {
    match cat.effective_database() {
        None => String::from(key),
        Some(db) => spg_sql::namespace::database_key(&db, schema_of(key), bare_of(key)),
    }
}

/// Write each bound collation of a body bare where `cat`'s path finds the
/// same collation by its bare name.
pub(crate) fn write_collations_for_path(s: &mut SelectStatement, cat: &Catalog) {
    each_name(s, &mut |c| write_collation_for_path(c, cat));
}

/// A bound collation name written bare where `cat`'s path finds the same
/// collation by its bare name.
pub(crate) fn write_collation_for_path(c: &mut String, cat: &Catalog) {
    if !is_qualified(c) || schema_of(c) == "pg_catalog" {
        return;
    }
    let key = in_database(cat, &qualified_key(schema_of(c), bare_of(c)));
    if reached(cat, bare_of(c)).is_some_and(|k| k == key) {
        *c = String::from(bare_of(c));
    }
}
