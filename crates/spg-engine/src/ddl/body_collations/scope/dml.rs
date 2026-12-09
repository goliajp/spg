//! The data-modifying statements of a routine body's walk: each target is
//! a relation, never a WITH query, and labels the statement's own level.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{DeleteStatement, InsertStatement, MergeStatement, UpdateStatement};
use spg_sql::namespace::bare_of;

use super::Walk;
use crate::substitute::{
    walk_delete_exprs_mut, walk_insert_exprs_mut, walk_merge_exprs_mut, walk_update_exprs_mut,
};

impl Walk<'_> {
    /// A DML statement's target, which is never a WITH query, with its label.
    fn target(&mut self, table: &mut String, alias: Option<&str>) {
        let label = String::from(alias.unwrap_or_else(|| bare_of(table)));
        let renamed = (self.relation)(table, false);
        self.hit |= renamed;
        self.label(label, renamed && alias.is_none());
    }

    pub(super) fn insert(&mut self, i: &mut InsertStatement) {
        let outer = self.ctes.len();
        self.with(&mut i.ctes);
        self.levels.push(Vec::new());
        if let Some(q) = &mut i.select_source {
            self.nested(q);
        }
        self.target(&mut i.table, i.alias.as_deref());
        let (ctes, source) = (core::mem::take(&mut i.ctes), i.select_source.take());
        let _ = walk_insert_exprs_mut(i, &mut |e| {
            self.expr(e);
            Ok(())
        });
        (i.ctes, i.select_source) = (ctes, source);
        self.levels.pop();
        self.ctes.truncate(outer);
    }

    pub(super) fn update(&mut self, u: &mut UpdateStatement) {
        let outer = self.ctes.len();
        self.with(&mut u.ctes);
        self.levels.push(Vec::new());
        self.target(&mut u.table, u.alias.as_deref());
        if let Some(src) = &mut u.from_sources {
            self.from(&mut src.from);
        }
        let ctes = core::mem::take(&mut u.ctes);
        let _ = walk_update_exprs_mut(u, &mut |e| {
            self.expr(e);
            Ok(())
        });
        u.ctes = ctes;
        self.levels.pop();
        self.ctes.truncate(outer);
    }

    pub(super) fn delete(&mut self, d: &mut DeleteStatement) {
        let outer = self.ctes.len();
        self.with(&mut d.ctes);
        self.levels.push(Vec::new());
        self.target(&mut d.table, d.alias.as_deref());
        if let Some(src) = &mut d.using {
            self.from(&mut src.from);
        }
        let ctes = core::mem::take(&mut d.ctes);
        let _ = walk_delete_exprs_mut(d, &mut |e| {
            self.expr(e);
            Ok(())
        });
        d.ctes = ctes;
        self.levels.pop();
        self.ctes.truncate(outer);
    }

    pub(super) fn merge(&mut self, m: &mut MergeStatement) {
        let outer = self.ctes.len();
        self.with(&mut m.ctes);
        self.levels.push(Vec::new());
        self.target(&mut m.target, m.target_alias.as_deref());
        if let Some(q) = &mut m.source_select {
            self.nested(q);
            if let Some(a) = &m.source_alias {
                self.label(a.clone(), false);
            }
        } else {
            let label = String::from(
                m.source_alias
                    .as_deref()
                    .unwrap_or_else(|| bare_of(&m.source)),
            );
            let renamed = self.name(&mut m.source, false);
            self.label(label, renamed && m.source_alias.is_none());
        }
        let (ctes, source) = (core::mem::take(&mut m.ctes), m.source_select.take());
        let _ = walk_merge_exprs_mut(m, &mut |e| {
            self.expr(e);
            Ok(())
        });
        (m.ctes, m.source_select) = (ctes, source);
        self.levels.pop();
        self.ctes.truncate(outer);
    }
}
