//! The expressions a catalog keeps as text: CHECK constraints, index keys
//! and predicates, trigger and rule conditions, rule commands, row
//! security policies, generated columns, column defaults and domain
//! constraints. PostgreSQL keeps them by OID, so they follow a renamed or
//! moved schema, function or type; here each is read back, the names it
//! keeps edited, and written again.

use alloc::format;
use alloc::string::{String, ToString};

use spg_sql::ast::{Expr, SelectStatement, Statement, TableRef};
use spg_sql::namespace::{SEP, bare_of, is_qualified, schema_of};
use spg_storage::ColumnSchema;

use super::dml_parts::{each_dml_part_named, merge_tables};
use super::schema_rename_names::rename_schema_in_node;
use crate::Engine;
use crate::substitute::{
    walk_delete_exprs_mut, walk_insert_exprs_mut, walk_merge_exprs_mut, walk_select_exprs_mut,
    walk_update_exprs_mut,
};

/// How a stored text's names change: `node` edits a call, a cast or any
/// other node, `table` a relation's name, `collation` a collation's,
/// `from_call` the function a FROM item calls; each says whether it
/// changed it.
pub(super) struct Edit<'a> {
    pub(super) node: &'a dyn Fn(&mut Expr) -> bool,
    pub(super) table: &'a dyn Fn(&mut String) -> bool,
    collation: &'a dyn Fn(&mut String) -> bool,
    from_call: &'a dyn Fn(&mut String) -> bool,
    /// a relation written `public.t` is handed over as public's key
    written_public: bool,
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
            from_call: &untouched,
            written_public: false,
            changed: core::cell::Cell::new(false),
        }
    }

    pub(super) fn with_collation(self, collation: &'a dyn Fn(&mut String) -> bool) -> Self {
        Self { collation, ..self }
    }

    pub(super) fn with_from_calls(self, from_call: &'a dyn Fn(&mut String) -> bool) -> Self {
        Self { from_call, ..self }
    }

    /// Hand a relation written with `public` over as public's key, so the
    /// path does not pick another schema's of the name.
    pub(super) fn with_written_public(self) -> Self {
        Self {
            written_public: true,
            ..self
        }
    }

    fn target(&self, name: &mut String, qualified: bool) {
        if self.written_public && qualified && !is_qualified(name) {
            *name = spg_sql::namespace::written_key(name);
        }
        self.name(name);
    }

    /// A FROM item's relation name and the functions it calls.
    fn relation(&self, t: &mut TableRef) {
        self.target(&mut t.name, t.qualified);
        let calls = (t.table_fn_call.iter_mut().map(|c| &mut c.0))
            .chain(t.rows_from.iter_mut().flatten().map(|(f, _)| f));
        for f in calls {
            if (self.from_call)(f) {
                self.changed.set(true);
            }
        }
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

/// `name`, the key `old\0f` of a name in schema `old`, named in `new`
/// instead: the parser keys every name it reads with a schema, so a `.` is
/// part of a quoted name such as `"s.x"`.
pub(super) fn rename_name(name: &mut String, old: &str, new: &str) -> bool {
    let hit = is_qualified(name) && schema_of(name) == old;
    if hit {
        *name = format!("{new}{SEP}{}", bare_of(name));
    }
    hit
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
    ed.relation(t);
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
    each_dml_part_named(
        &mut s.ctes,
        None,
        &mut |q| edit_select_rest(q, ed),
        &mut |t| edit_table_ref(t, ed),
        &mut |e| edit_expr(e, ed),
        &mut |t| ed.name(t),
    );
    if let Some(from) = &mut s.from {
        let items =
            core::iter::once(&mut from.primary).chain(from.joins.iter_mut().map(|j| &mut j.table));
        for t in items {
            ed.relation(t);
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
    edit_statement(&mut stmt, ed);
    ed.changed.get().then(|| stmt.to_string())
}

/// Each name `stmt` keeps edited through `ed`, each node once.
pub(super) fn edit_statement(stmt: &mut Statement, ed: &Edit<'_>) {
    let mut exprs = |e: &mut Expr| {
        edit_expr(e, ed);
        Ok(())
    };
    // the walkers below reach the expressions of each WITH query and source
    // query, not an UPDATE's FROM or a DELETE's USING
    let mut select = |q: &mut SelectStatement| edit_select_rest(q, ed);
    let mut table = |t: &mut TableRef| edit_table_ref(t, ed);
    let mut on = |e: &mut Expr| edit_expr(e, ed);
    let mut target = |t: &mut String| ed.name(t);
    let _ = match stmt {
        Statement::Select(s) => {
            edit_select(s, ed);
            Ok(())
        }
        Statement::Insert(i) => {
            ed.target(&mut i.table, i.table_qualified);
            if let Some(src) = &mut i.select_source {
                edit_select_rest(src, ed);
            }
            let (s, t, o, n) = (&mut select, &mut table, &mut on, &mut target);
            each_dml_part_named(&mut i.ctes, None, s, t, o, n);
            walk_insert_exprs_mut(i, &mut exprs)
        }
        Statement::Update(u) => {
            ed.target(&mut u.table, u.table_qualified);
            let from = u.from_sources.as_deref_mut();
            let (s, t, o, n) = (&mut select, &mut table, &mut on, &mut target);
            each_dml_part_named(&mut u.ctes, from, s, t, o, n);
            walk_update_exprs_mut(u, &mut exprs)
        }
        Statement::Delete(d) => {
            ed.target(&mut d.table, d.table_qualified);
            let from = d.using.as_deref_mut();
            let (s, t, o, n) = (&mut select, &mut table, &mut on, &mut target);
            each_dml_part_named(&mut d.ctes, from, s, t, o, n);
            walk_delete_exprs_mut(d, &mut exprs)
        }
        Statement::Merge(m) => {
            merge_tables(m, &mut target);
            if let Some(src) = &mut m.source_select {
                edit_select_rest(src, ed);
            }
            let (s, t, o, n) = (&mut select, &mut table, &mut on, &mut target);
            each_dml_part_named(&mut m.ctes, None, s, t, o, n);
            walk_merge_exprs_mut(m, &mut exprs)
        }
        _ => Ok(()),
    };
}

impl Engine {
    /// Every expression the catalog keeps as text, its names in schema
    /// `old` named in `new`.
    pub(super) fn rename_schema_in_expressions(&mut self, old: &str, new: &str) {
        let name = |t: &mut String| rename_name(t, old, new);
        let named = |n: &mut Expr| rename_schema_in_node(n, old, new);
        let ed = (Edit::new(&named, &name).with_collation(&name)).with_from_calls(&name);
        let expr = |text: &str, _: &[ColumnSchema]| expr_edited(text, &ed);
        let stmt = |text: &str| statement_edited(text, &ed);
        self.edit_stored_texts(&expr, &stmt);
        // a view's relations have already followed, and are not renamed twice
        self.rewrite_view_bodies(|body| statement_edited(body, &ed));
        self.edit_standard_bodies(&ed);
    }
}
