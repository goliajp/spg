//! The expressions a catalog keeps as text: CHECK constraints, index keys
//! and predicates, trigger and rule conditions, rule commands, row
//! security policies, generated columns, column defaults and domain
//! constraints. PostgreSQL keeps them by OID, so they follow a renamed or
//! moved schema, function or type; here each is read back, the names it
//! keeps edited, and written again.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_sql::ast::{
    CastTarget, Cte, CteBody, Expr, SelectStatement, Statement, TableRef, UpdateFromSources,
};
use spg_sql::namespace::{SEP, bare_of, is_qualified, schema_of};
use spg_storage::ColumnSchema;

use crate::Engine;
use crate::substitute::{
    walk_delete_exprs_mut, walk_insert_exprs_mut, walk_select_exprs_mut, walk_update_exprs_mut,
};

/// How a stored text's names change: `node` edits a call, a cast or any
/// other node, `table` a relation's name, `collation` a collation's; each
/// says whether it changed it.
pub(super) struct Edit<'a> {
    pub(super) node: &'a dyn Fn(&mut Expr) -> bool,
    pub(super) table: &'a dyn Fn(&mut String) -> bool,
    collation: &'a dyn Fn(&mut String) -> bool,
    changed: core::cell::Cell<bool>,
}

fn untouched(_: &mut String) -> bool {
    false
}

impl<'a> Edit<'a> {
    pub(super) fn new(
        node: &'a dyn Fn(&mut Expr) -> bool,
        table: &'a dyn Fn(&mut String) -> bool,
    ) -> Self {
        Self {
            node,
            table,
            collation: &untouched,
            changed: core::cell::Cell::new(false),
        }
    }

    pub(super) fn with_collation(self, collation: &'a dyn Fn(&mut String) -> bool) -> Self {
        Self { collation, ..self }
    }

    fn collation(&self, name: &mut String) {
        if (self.collation)(name) {
            self.changed.set(true);
        }
    }

    fn name(&self, name: &mut String) {
        if (self.table)(name) {
            self.changed.set(true);
        }
    }
}

/// `name` in schema `old`, written `old.f` or as the key `old\0f`, named in
/// `new` instead.
fn renamed(name: &str, old: &str, new: &str) -> Option<String> {
    let rest = name.strip_prefix(old)?;
    let sep = rest.chars().next().filter(|c| *c == '.' || *c == SEP)?;
    Some(format!("{new}{sep}{}", &rest[sep.len_utf8()..]))
}

fn rename_name(name: &mut String, old: &str, new: &str) -> bool {
    renamed(name, old, new).map(|r| *name = r).is_some()
}

/// A collation name in schema `old` named in `new`: only the key `old\0c`
/// carries a schema, a `.` being part of a quoted name such as
/// `"en_US.utf8"`.
fn rename_collation(name: &mut String, old: &str, new: &str) -> bool {
    let hit = is_qualified(name) && schema_of(name) == old;
    if hit {
        *name = format!("{new}{SEP}{}", bare_of(name));
    }
    hit
}

/// What a statement holds beside the expressions its walker visits: each
/// WITH query, the query an INSERT or a MERGE in a WITH reads, and the
/// FROM of an UPDATE or the USING of a DELETE.
pub(super) fn each_dml_part(
    ctes: &mut [Cte],
    from: Option<&mut UpdateFromSources>,
    select: &mut dyn FnMut(&mut SelectStatement),
    table: &mut dyn FnMut(&mut TableRef),
    on: &mut dyn FnMut(&mut Expr),
) {
    for c in ctes {
        match &mut c.body {
            CteBody::Select(q) => select(q),
            CteBody::Insert(i) => {
                each_dml_part(&mut i.ctes, None, select, table, on);
                if let Some(q) = &mut i.select_source {
                    select(q);
                }
            }
            CteBody::Update(u) => {
                each_dml_part(
                    &mut u.ctes,
                    u.from_sources.as_deref_mut(),
                    select,
                    table,
                    on,
                );
            }
            CteBody::Delete(d) => {
                each_dml_part(&mut d.ctes, d.using.as_deref_mut(), select, table, on)
            }
            CteBody::Merge(m) => {
                each_dml_part(&mut m.ctes, None, select, table, on);
                if let Some(q) = &mut m.source_select {
                    select(q);
                }
            }
        }
    }
    if let Some(src) = from {
        table(&mut src.from.primary);
        for j in &mut src.from.joins {
            table(&mut j.table);
            if let Some(e) = &mut j.on {
                on(e);
            }
        }
    }
}

fn edit_expr(e: &mut Expr, ed: &Edit<'_>) {
    let _ = e.for_each_node_mut::<()>(
        &mut |n| {
            if (ed.node)(n) {
                ed.changed.set(true);
            }
            if let Expr::Collate { collation, .. } = n {
                ed.collation(collation);
            }
            Ok(())
        },
        &mut |s| {
            edit_select(s, ed);
            Ok(())
        },
    );
}

fn edit_table_ref(t: &mut TableRef, ed: &Edit<'_>) {
    ed.name(&mut t.name);
    let _ = t.try_for_each_slot_mut::<()>(&mut |slot| {
        match slot {
            spg_sql::ast::FromSlot::Expr(e) => edit_expr(e, ed),
            spg_sql::ast::FromSlot::Select(s) => edit_select(s, ed),
        }
        Ok(())
    });
}

fn edit_select(s: &mut SelectStatement, ed: &Edit<'_>) {
    edit_select_rest(s, ed);
    let _ = walk_select_exprs_mut(s, &mut |e| {
        edit_expr(e, ed);
        Ok(())
    });
}

/// What `s` holds beside the expressions its walker visits, which already
/// reaches every WITH query, FROM subquery and UNION peer: an edit is not
/// idempotent (`s` renamed to `"s.y"`), so each node is edited once.
fn edit_select_rest(s: &mut SelectStatement, ed: &Edit<'_>) {
    each_dml_part(
        &mut s.ctes,
        None,
        &mut |q| edit_select_rest(q, ed),
        &mut |t| edit_table_ref(t, ed),
        &mut |e| edit_expr(e, ed),
    );
    if let Some(from) = &mut s.from {
        let items =
            core::iter::once(&mut from.primary).chain(from.joins.iter_mut().map(|j| &mut j.table));
        for t in items {
            ed.name(&mut t.name);
            let _ = t.try_for_each_slot_mut::<()>(&mut |slot| {
                if let spg_sql::ast::FromSlot::Select(q) = slot {
                    edit_select_rest(q, ed);
                }
                Ok(())
            });
        }
    }
    for (_, peer) in &mut s.unions {
        edit_select_rest(peer, ed);
    }
    for c in s.order_by.iter_mut().filter_map(|o| o.collation.as_mut()) {
        ed.collation(c);
    }
}

/// `text`, an expression as the catalog keeps it, edited; `None` when the
/// edit changes nothing.
pub(super) fn expr_edited(text: &str, ed: &Edit<'_>) -> Option<String> {
    let mut e = spg_sql::parser::parse_expression(text).ok()?;
    ed.changed.set(false);
    edit_expr(&mut e, ed);
    ed.changed.get().then(|| e.to_string())
}

/// `text`, a statement a rule runs, the same way.
pub(super) fn statement_edited(text: &str, ed: &Edit<'_>) -> Option<String> {
    let mut stmt = spg_sql::parser::parse_stored_statement(text).ok()?;
    ed.changed.set(false);
    let mut exprs = |e: &mut Expr| {
        edit_expr(e, ed);
        Ok(())
    };
    // the walkers below reach the expressions of each WITH query and source
    // query, not an UPDATE's FROM or a DELETE's USING
    let mut select = |q: &mut SelectStatement| edit_select_rest(q, ed);
    let mut table = |t: &mut TableRef| edit_table_ref(t, ed);
    let mut on = |e: &mut Expr| edit_expr(e, ed);
    let _ = match &mut stmt {
        Statement::Select(s) => {
            edit_select(s, ed);
            Ok(())
        }
        Statement::Insert(i) => {
            ed.name(&mut i.table);
            if let Some(src) = &mut i.select_source {
                edit_select_rest(src, ed);
            }
            each_dml_part(&mut i.ctes, None, &mut select, &mut table, &mut on);
            walk_insert_exprs_mut(i, &mut exprs)
        }
        Statement::Update(u) => {
            ed.name(&mut u.table);
            let from = u.from_sources.as_deref_mut();
            each_dml_part(&mut u.ctes, from, &mut select, &mut table, &mut on);
            walk_update_exprs_mut(u, &mut exprs)
        }
        Statement::Delete(d) => {
            ed.name(&mut d.table);
            let from = d.using.as_deref_mut();
            each_dml_part(&mut d.ctes, from, &mut select, &mut table, &mut on);
            walk_delete_exprs_mut(d, &mut exprs)
        }
        _ => Ok(()),
    };
    ed.changed.get().then(|| stmt.to_string())
}

/// Each stored expression, given the columns it reads, rewritten by an
/// [`Edit`] made for them.
pub(super) type ExprEdit<'a> = &'a dyn Fn(&str, &[ColumnSchema]) -> Option<String>;

fn edit_slot(slot: &mut String, cols: &[ColumnSchema], f: ExprEdit<'_>) -> bool {
    f(slot, cols).map(|r| *slot = r).is_some()
}

fn edit_opt(slot: &mut Option<String>, cols: &[ColumnSchema], f: ExprEdit<'_>) -> bool {
    slot.as_mut().is_some_and(|s| edit_slot(s, cols, f))
}

impl Engine {
    /// Every expression the catalog keeps as text, its names in schema
    /// `old` named in `new`.
    pub(super) fn rename_schema_in_expressions(&mut self, old: &str, new: &str) {
        let node = |n: &mut Expr| match n {
            Expr::FunctionCall { name, .. } => rename_name(name, old, new),
            Expr::Cast {
                target: CastTarget::Named(t),
                ..
            } => rename_name(t, old, new),
            _ => false,
        };
        let table = |t: &mut String| rename_name(t, old, new);
        let coll = |c: &mut String| rename_collation(c, old, new);
        let ed = Edit::new(&node, &table).with_collation(&coll);
        let expr = |text: &str, _: &[ColumnSchema]| expr_edited(text, &ed);
        let stmt = |text: &str| statement_edited(text, &ed);
        self.edit_stored_texts(&expr, &stmt);
        // the relation references have already followed the individual moves
        let view = Edit::new(&node, &|_| false).with_collation(&coll);
        self.rewrite_view_bodies(|body| statement_edited(body, &view));
        self.edit_standard_bodies(&Edit::new(&|_| false, &|_| false).with_collation(&coll));
    }

    /// Every expression the catalog keeps as text through `expr`, and each
    /// statement a rule runs through `stmt`, in the session's database; a
    /// table is written only when one of its expressions changes.
    pub(super) fn edit_stored_texts(
        &mut self,
        expr: ExprEdit<'_>,
        stmt: &dyn Fn(&str) -> Option<String>,
    ) {
        let cat = self.active_catalog_mut();
        for key in cat.table_names() {
            let Some(t) = cat.get(&key).filter(|_| cat.in_current_database(&key)) else {
                continue;
            };
            let mut schema = t.schema().clone();
            let cols = schema.columns.clone();
            let mut changed = false;
            for c in &mut schema.checks {
                changed |= edit_slot(&mut c.expr, &cols, expr);
            }
            for p in &mut schema.policies {
                changed |= edit_opt(&mut p.using_expr, &cols, expr);
                changed |= edit_opt(&mut p.with_check_expr, &cols, expr);
            }
            for c in &mut schema.columns {
                changed |= edit_opt(&mut c.generated_stored_expr, &cols, expr);
                changed |= edit_opt(&mut c.default_text, &cols, expr);
                changed |= edit_opt(&mut c.runtime_default, &cols, expr);
            }
            let mut indices: Vec<_> = t
                .indices()
                .iter()
                .map(|i| (i.expression.clone(), i.partial_predicate.clone()))
                .collect();
            let mut index_changed = false;
            for (e, p) in &mut indices {
                index_changed |= edit_opt(e, &cols, expr);
                index_changed |= edit_opt(p, &cols, expr);
            }
            if !changed && !index_changed {
                continue;
            }
            let Some(t) = cat.get_mut(&key) else {
                continue;
            };
            if changed {
                *t.schema_mut() = schema;
            }
            if index_changed {
                for (i, (e, p)) in t.indices_mut().iter_mut().zip(indices) {
                    i.expression = e;
                    i.partial_predicate = p;
                }
            }
        }
        let here: Vec<bool> = (cat.triggers().iter())
            .map(|t| cat.in_current_database(&t.table))
            .collect();
        for (t, _) in cat.triggers_mut().iter_mut().zip(here).filter(|(_, h)| *h) {
            edit_slot(&mut t.when_condition, &[], expr);
        }
        let here: Vec<bool> = (cat.rules().iter())
            .map(|r| cat.in_current_database(&r.table))
            .collect();
        for (r, _) in cat.rules_mut().iter_mut().zip(here).filter(|(_, h)| *h) {
            edit_slot(&mut r.when_condition, &[], expr);
            for c in &mut r.commands {
                if let Some(s) = stmt(c) {
                    *c = s;
                }
            }
        }
        let domains: Vec<_> = (cat.domain_types().values())
            .filter(|d| cat.in_current_database(&d.name))
            .filter_map(|d| {
                let mut d = d.clone();
                let mut changed = edit_opt(&mut d.default, &[], expr);
                for c in &mut d.checks {
                    changed |= edit_slot(&mut c.expr, &[], expr);
                }
                changed.then_some(d)
            })
            .collect();
        for d in domains {
            cat.replace_domain_type(d);
        }
    }
}
