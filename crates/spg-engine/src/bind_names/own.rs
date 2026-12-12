//! The relations a statement names, bound when it starts.
//!
//! A function or trigger the statement calls can move the search path
//! before the executor reads a bare name; PostgreSQL 18.6 has already
//! resolved every relation the statement names by then. Each bare name the
//! path reaches is rewritten as if its schema had been written: a key in
//! `public` keeps its spelling and is marked written, a key in another
//! schema becomes `s2\0u` under the alias `u`, so qualifiers, messages and
//! join keys still read the name the user wrote.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    Cte, CteBody, DeleteStatement, Expr, FromSlot, InsertStatement, OnConflictAction, SelectItem,
    SelectStatement, Statement, TableRef, UpdateFromSources, UpdateStatement,
};
use spg_sql::namespace::{SEP, is_qualified};
use spg_storage::Catalog;

struct Bind<'a> {
    cat: &'a Catalog,
}

impl Bind<'_> {
    /// The key a bare relation name is bound to. Tables and views are
    /// looked up first: `stored_relation_key` lists every table's implicit
    /// sequences before it finds anything else, and a view read is a hot
    /// path.
    fn key(&self, name: &str, qualified: bool) -> Option<String> {
        if qualified || is_qualified(name) || name.starts_with(SEP) || name.starts_with("__spg_") {
            return None;
        }
        let cat = self.cat;
        let key = if let Some(t) = cat.get_written(name, false) {
            t.schema().name.clone()
        } else if let Some(v) = cat.view(name) {
            v.name.clone()
        } else if crate::select::meta_view_named(name).is_some()
            || spg_sql::catalog_registry::is_catalog_relation(name)
        {
            return None;
        } else {
            // a name the path does not reach now stays missing, even if a call
            // later moves the path to where it lives
            let Some(key) = crate::qualify::stored_relation_key(cat, name, false) else {
                return Some(format!("{SEP}{name}"));
            };
            key
        };
        // a session's temporary relation: its namespace does not move with the path
        if !is_qualified(&key) && key != name {
            return None;
        }
        Some(key)
    }

    fn target(&self, table: &mut String, qualified: &mut bool, alias: &mut Option<String>) {
        if let Some(k) = self.key(table, *qualified) {
            let written = core::mem::replace(table, k);
            *qualified = true;
            if is_qualified(table) {
                alias.get_or_insert(written);
            }
        }
    }

    fn table_ref(&self, t: &mut TableRef) {
        if let Some(k) = self.key(&t.name, t.qualified) {
            let written = core::mem::replace(&mut t.name, k);
            t.qualified = true;
            if is_qualified(&t.name) && t.alias.is_none() {
                t.alias = Some(written);
                t.alias_is_written_name = true;
            }
        }
    }

    fn select(&self, s: &mut SelectStatement, names: &[String]) {
        crate::qualify::for_each_relation_ref(s, names, &mut |t, _| self.table_ref(t));
    }

    /// The subqueries in one of the statement's own expressions; each walks
    /// its own WITH list itself.
    fn expr(&self, e: &mut Expr, names: &[String]) {
        let Ok(()) = e.for_each_subquery_mut::<core::convert::Infallible>(&mut |sub| {
            self.select(sub, names);
            Ok(())
        });
    }

    fn items(&self, items: Option<&mut Vec<SelectItem>>, names: &[String]) {
        for it in items.into_iter().flatten() {
            if let SelectItem::Expr { expr, .. } = it {
                self.expr(expr, names);
            }
        }
    }

    /// A WITH list, each query with the names before it; returns the names
    /// the statement's body sees.
    fn ctes(&self, ctes: &mut [Cte], outer: &[String], selects: bool) -> Vec<String> {
        let mut scope = outer.to_vec();
        crate::qualify::for_each_cte_scope(ctes, &mut scope, |cte, names| match &mut cte.body {
            CteBody::Select(body) if selects => self.select(body, names),
            CteBody::Insert(i) => self.insert(i, names),
            CteBody::Update(u) => self.update(u, names),
            CteBody::Delete(d) => self.delete(d, names),
            CteBody::Select(_) | CteBody::Merge(_) => {}
        });
        scope
    }

    /// An UPDATE's FROM or a DELETE's USING as written; the lowered copies
    /// of it sit in the statement's own WHERE and SET subqueries.
    fn sources(&self, src: Option<&mut UpdateFromSources>, names: &[String]) {
        let Some(src) = src else {
            return;
        };
        let from = &mut src.from;
        let mut refs: Vec<&mut TableRef> = alloc::vec![&mut from.primary];
        for j in &mut from.joins {
            if let Some(on) = &mut j.on {
                self.expr(on, names);
            }
            refs.push(&mut j.table);
        }
        for t in refs {
            let is_cte = !t.qualified && names.contains(&t.name);
            if t.lateral_subquery.is_none() && crate::qualify::is_plain_relation_ref(t) && !is_cte {
                self.table_ref(t);
            }
            let Ok(()) = t.try_for_each_slot_mut::<core::convert::Infallible>(&mut |slot| {
                match slot {
                    FromSlot::Select(sub) => self.select(sub, names),
                    FromSlot::Expr(e) => self.expr(e, names),
                }
                Ok(())
            });
        }
        for e in crate::substitute::source_exprs(Some(src)) {
            self.expr(e, names);
        }
    }

    fn insert(&self, i: &mut InsertStatement, outer: &[String]) {
        self.target(&mut i.table, &mut i.table_qualified, &mut i.alias);
        let names = self.ctes(&mut i.ctes, outer, true);
        for cell in i.rows.iter_mut().flatten() {
            self.expr(cell, &names);
        }
        if let Some(s) = &mut i.select_source {
            self.select(s, &names);
        }
        if let Some(oc) = &mut i.on_conflict
            && let OnConflictAction::Update {
                assignments,
                where_,
            } = &mut oc.action
        {
            for (_, e) in assignments.iter_mut() {
                self.expr(e, &names);
            }
            if let Some(w) = where_ {
                self.expr(w, &names);
            }
        }
        self.items(i.returning.as_mut(), &names);
    }

    fn update(&self, u: &mut UpdateStatement, outer: &[String]) {
        self.target(&mut u.table, &mut u.table_qualified, &mut u.alias);
        let names = self.ctes(&mut u.ctes, outer, true);
        for (_, e) in u.assignments.iter_mut() {
            self.expr(e, &names);
        }
        if let Some(w) = &mut u.where_ {
            self.expr(w, &names);
        }
        self.sources(u.from_sources.as_deref_mut(), &names);
        self.items(u.returning.as_mut(), &names);
    }

    fn delete(&self, d: &mut DeleteStatement, outer: &[String]) {
        self.target(&mut d.table, &mut d.table_qualified, &mut d.alias);
        let names = self.ctes(&mut d.ctes, outer, true);
        if let Some(w) = &mut d.where_ {
            self.expr(w, &names);
        }
        self.sources(d.using.as_deref_mut(), &names);
        self.items(d.returning.as_mut(), &names);
    }

    fn statement(&self, stmt: &mut Statement) {
        match stmt {
            Statement::Insert(i) => self.insert(i, &[]),
            Statement::Update(u) => self.update(u, &[]),
            Statement::Delete(d) => self.delete(d, &[]),
            Statement::Select(s) => {
                // the SELECT bodies of its WITH list are walked with it
                self.select(s, &[]);
                self.ctes(&mut s.ctes, &[], false);
            }
            Statement::Explain(e) => self.statement(&mut e.inner),
            _ => {}
        }
    }
}

/// Binds each bare relation name `stmt` writes itself to the key the
/// search path reaches now.
pub(super) fn statement(cat: &Catalog, stmt: &mut Statement) {
    Bind { cat }.statement(stmt);
}
