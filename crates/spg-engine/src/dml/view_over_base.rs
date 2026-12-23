//! INSERT, UPDATE, DELETE and MERGE into an updatable view, as the same
//! statement over the view's base table.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    DeleteStatement, Expr, InsertStatement, MergeAction, MergeStatement, OnConflictAction,
    UpdateFromSources, UpdateStatement,
};
use spg_sql::namespace::bare_of;
use spg_storage::ColumnSchema;

use super::ViewRedirect;
use super::view_refs::{ViewRefs, each_column, name_base, unmark};
use crate::bind_names::BaseOrder;
use crate::subquery::scope_names::Scope;
use crate::{Engine, EngineError};

impl ViewRedirect {
    /// The view's condition, its base table known by `name`.
    pub(super) fn where_named(&self, name: &str) -> Option<Expr> {
        let mut w = self.where_at_base.clone();
        if let Some(w) = &mut w {
            name_base(w, name);
        }
        w
    }
}

impl Engine {
    fn view_refs(
        &self,
        view: &str,
        vr: &ViewRedirect,
        alias: Option<&String>,
        src: Option<&UpdateFromSources>,
    ) -> ViewRefs<'_> {
        let name = alias.cloned().unwrap_or_else(|| bare_of(view).into());
        let mut refs = ViewRefs::of_view(self.active_catalog(), view, vr, &name);
        // a release before 9.2.0 left a missing name to the row that read it
        refs.strict = !crate::replay_mode::older_release();
        refs.join = src.map(|s| {
            let tables = core::iter::once(&s.from.primary)
                .chain(s.from.joins.iter().map(|j| &j.table))
                .flat_map(|t| self.one_source_columns(t));
            (s.from.clone(), tables.collect())
        });
        refs
    }

    /// The base table an INSERT into the auto-updatable view `view` writes,
    /// and the base column each of the view's columns it names is, `names`
    /// or all in order; `None` for a computed one.
    pub(crate) fn view_written_columns(
        &self,
        view: &str,
        names: Option<&[String]>,
    ) -> Option<(String, Vec<Option<String>>)> {
        let vr = super::view_shape::of_view(self, view, BaseOrder::TableFirst).ok()?;
        let refs = self.view_refs(view, &vr, None, None);
        let base_of =
            |name: &str| match (refs.columns.iter()).find(|(c, _)| c.eq_ignore_ascii_case(name)) {
                Some((_, Expr::Column(c))) => Some(c.name.clone()),
                _ => None,
            };
        let cols = match names {
            Some(names) => names.iter().map(|n| base_of(n)).collect(),
            None => refs.columns.iter().map(|(n, _)| base_of(n)).collect(),
        };
        Some((vr.base, cols))
    }

    fn view_columns(&self, view: &str) -> Vec<ColumnSchema> {
        crate::describe::describe_view_columns(self.active_catalog(), view)
    }

    /// `stmt` over the base of the view it names; the view's own condition
    /// is the caller's to add.
    pub(super) fn update_over_base(
        &self,
        stmt: &UpdateStatement,
        vr: &ViewRedirect,
    ) -> Result<UpdateStatement, EngineError> {
        let resolved = self.resolve_update_from_leaves(stmt, &self.view_columns(&stmt.table))?;
        let mut out = resolved.unwrap_or_else(|| stmt.clone());
        let src = out.from_sources.as_deref();
        let refs = self.view_refs(&stmt.table, vr, out.alias.as_ref(), src);
        for (target, e) in &mut out.assignments {
            refs.target(target)?;
            refs.expr(e)?;
        }
        if let Some(w) = &mut out.where_ {
            refs.expr(w)?;
        }
        refs.sources(out.from_sources.as_deref_mut())?;
        if let Some(items) = &mut out.returning {
            refs.items(items)?;
        }
        out.alias = Some(refs.name);
        out.table = crate::bind_names::exact_name(self.active_catalog(), &vr.base);
        Ok(out)
    }

    pub(super) fn delete_over_base(
        &self,
        stmt: &DeleteStatement,
        vr: &ViewRedirect,
    ) -> Result<DeleteStatement, EngineError> {
        let resolved = self.resolve_delete_using_leaves(stmt, &self.view_columns(&stmt.table))?;
        let mut out = resolved.unwrap_or_else(|| stmt.clone());
        let refs = self.view_refs(&stmt.table, vr, out.alias.as_ref(), out.using.as_deref());
        if let Some(w) = &mut out.where_ {
            refs.expr(w)?;
        }
        refs.sources(out.using.as_deref_mut())?;
        if let Some(items) = &mut out.returning {
            refs.items(items)?;
        }
        out.alias = Some(refs.name);
        out.table = crate::bind_names::exact_name(self.active_catalog(), &vr.base);
        Ok(out)
    }

    pub(super) fn merge_over_base(
        &self,
        stmt: &MergeStatement,
        vr: &ViewRedirect,
    ) -> Result<MergeStatement, EngineError> {
        let mut refs = self.view_refs(&stmt.target, vr, stmt.target_alias.as_ref(), None);
        let cat = self.active_catalog();
        let mut cols: Vec<String> = match &stmt.source_select {
            Some(s) => {
                let typing = crate::describe::Typing::Static;
                let cols = crate::describe::describe_select_columns(s, cat, typing, &[], 0);
                cols.into_iter().map(|c| c.name).collect()
            }
            None => (cat.get(&stmt.source))
                .map(|t| t.schema().columns.iter().map(|c| c.name.clone()).collect())
                .unwrap_or_default(),
        };
        for (c, named) in cols.iter_mut().zip(&stmt.source_column_aliases) {
            c.clone_from(named);
        }
        let known = String::from(stmt.source_name());
        refs.source = Some(Scope::of_item(known, cols.into_iter().collect()));
        let write = |name: &mut String| {
            if let Some(cc) = vr.computed.iter().find(|cc| cc.name == *name) {
                return Err(super::view_computed_col_write_err(
                    "merge into",
                    &cc.origin_col,
                    &cc.origin_view,
                ));
            }
            if !refs.strict {
                return refs.target(name).or(Ok(()));
            }
            refs.target(name)
        };
        let mut out = stmt.clone();
        refs.expr(&mut out.on)?;
        for cl in &mut out.clauses {
            if let Some(cond) = &mut cl.condition {
                refs.expr(cond)?;
            }
            match &mut cl.action {
                MergeAction::Update { assignments } => {
                    for (target, e) in assignments {
                        write(target)?;
                        refs.expr(e)?;
                    }
                }
                MergeAction::Insert {
                    columns, values, ..
                } => {
                    if columns.is_empty() {
                        let all = refs.columns.iter().map(|(n, _)| n.clone());
                        *columns = all.take(values.len().max(1)).collect();
                    }
                    columns.iter_mut().try_for_each(write)?;
                    values.iter_mut().try_for_each(|e| refs.expr(e))?;
                }
                MergeAction::Delete | MergeAction::DoNothing => {}
            }
        }
        if let Some(items) = &mut out.returning {
            refs.items(items)?;
        }
        out.target_alias = Some(refs.name);
        out.target.clone_from(&vr.base);
        Ok(out)
    }

    pub(super) fn insert_over_base(
        &self,
        stmt: &mut InsertStatement,
        vr: &ViewRedirect,
    ) -> Result<(), EngineError> {
        let refs = self.view_refs(&stmt.table, vr, stmt.alias.as_ref(), None);
        let cols = match stmt.columns.take() {
            Some(cols) => cols,
            // a list as long as the rows, in the view's order
            None => {
                let n = match &stmt.select_source {
                    Some(s) => {
                        let cat = self.active_catalog();
                        let typing = crate::describe::Typing::Static;
                        crate::describe::describe_select_columns(s, cat, typing, &[], 0).len()
                    }
                    None => stmt.rows.iter().map(Vec::len).max().unwrap_or(0),
                };
                let all = refs.columns.iter().map(|(n, _)| n.clone());
                all.take(if n == 0 { usize::MAX } else { n }).collect()
            }
        };
        let mut base = Vec::with_capacity(cols.len());
        for mut c in cols {
            if let Some(cc) = vr.computed.iter().find(|cc| cc.name == c) {
                return Err(super::view_computed_col_write_err(
                    "insert into",
                    &cc.origin_col,
                    &cc.origin_view,
                ));
            }
            refs.target(&mut c)?;
            base.push(c);
        }
        if let Some(oc) = &mut stmt.on_conflict {
            for t in &mut oc.target {
                refs.mark(&mut t.expr)?;
                each_column(&mut t.expr, &mut unmark);
            }
            if let Some(w) = &mut oc.index_where {
                refs.mark(w)?;
                each_column(w, &mut unmark);
            }
            if let OnConflictAction::Update {
                assignments,
                where_,
            } = &mut oc.action
            {
                for (target, e) in assignments {
                    refs.target(target)?;
                    refs.expr(e)?;
                }
                if let Some(w) = where_ {
                    refs.expr(w)?;
                }
            }
        }
        if let Some(items) = &mut stmt.returning {
            refs.items(items)?;
        }
        let name = refs.name;
        stmt.columns = Some(base);
        stmt.alias = Some(name);
        stmt.table.clone_from(&vr.base);
        Ok(())
    }
}
