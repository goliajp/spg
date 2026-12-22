//! The relations a statement names, looked up in the order PostgreSQL
//! analyses them: a level's WITH bodies, its FROM, then its expressions.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Cte, FromClause, FromJoin, SelectItem, SelectStatement, TableRef};
use spg_storage::ColumnSchema;

use super::{collect_nested_selects, collect_nested_selects_of_table};
use crate::EngineError;

/// Whether `from` names a relation whose rows are not its own: a parent
/// reads its children, a view its body. A derived item only has its alias
/// for a name.
pub(super) fn any_expands(cat: &spg_storage::Catalog, from: &FromClause) -> bool {
    let mut views = Vec::new();
    core::iter::once(&from.primary)
        .chain(from.joins.iter().map(|j| &j.table))
        .any(|t| {
            if t.names_a_relation() {
                crate::system_catalog::collect_view_refs(t, cat, &mut views);
            }
            !views.is_empty() || crate::partition::ref_has_children(cat, t)
        })
}

impl crate::Engine {
    /// Every FROM item that NAMES a relation names one that
    /// exists.
    ///
    /// Describe reads no rows, so without this a misspelled table passed
    /// Parse; PostgreSQL refuses at Parse. A name reaches rows by six routes
    /// (table, view, sequence, CTE, synthesised catalog view, meta view), and
    /// the check fires only when every one of them says no.
    ///
    /// # Errors
    /// [`spg_storage::StorageError::TableNotFound`] for the first
    /// unresolvable name, which is the message and the SQLSTATE (42P01)
    /// the read path already produces for it.
    pub(crate) fn validate_from_relations(
        &self,
        stmt: &SelectStatement,
        cat: &spg_storage::Catalog,
    ) -> Result<(), EngineError> {
        let mut ctes_in_scope: Vec<String> = Vec::new();
        self.check_select_relations(stmt, cat, &mut ctes_in_scope)
    }

    pub(super) fn check_select_relations(
        &self,
        stmt: &SelectStatement,
        cat: &spg_storage::Catalog,
        ctes_in_scope: &mut Vec<String>,
    ) -> Result<(), EngineError> {
        let outer = ctes_in_scope.len();
        self.check_with_relations(stmt, cat, ctes_in_scope)?;
        let result = self.check_select_relations_inner(stmt, cat, ctes_in_scope);
        ctes_in_scope.truncate(outer);
        result
    }

    /// What PostgreSQL refuses first in `stmt`, whose own operands were
    /// `refused` over `cols`: it analyses the WITH bodies, then the FROM join
    /// by join, each with its ON, then the other expressions. `with` holds
    /// the enclosing levels' WITH queries.
    pub(crate) fn refused_first<'c>(
        &self,
        stmt: &SelectStatement,
        (cols, own_params): (&[ColumnSchema], bool),
        cat: &spg_storage::Catalog,
        with: impl Iterator<Item = &'c Cte>,
        refused: EngineError,
    ) -> EngineError {
        let mut names = with.map(|c| c.name.clone()).collect();
        if let Err(missing) = self.check_with_relations(stmt, cat, &mut names) {
            return missing;
        }
        let Err((joins, missing)) = self.missing_in_from(stmt, cat, &mut names) else {
            return refused;
        };
        let mut before = SelectStatement {
            from: stmt.from.clone(),
            ..SelectStatement::default()
        };
        if let Some(from) = &mut before.from {
            from.joins.truncate(joins);
        }
        let mysql = self.sess().speaks_mysql;
        crate::operand_types::check_level_of(stmt, &before, cols, cat, mysql, own_params)
            .err()
            .unwrap_or(missing)
    }

    fn check_with_relations(
        &self,
        stmt: &SelectStatement,
        cat: &spg_storage::Catalog,
        ctes_in_scope: &mut Vec<String>,
    ) -> Result<(), EngineError> {
        // A CTE is visible to its own body, to the CTEs after it, and to the
        // statement itself; under WITH RECURSIVE, to the ones before it too.
        // A release before 9.2.0 did not see that far.
        let recursive =
            stmt.ctes.iter().any(|c| c.recursive) && !crate::replay_mode::older_release();
        if recursive {
            ctes_in_scope.extend(stmt.ctes.iter().map(|c| c.name.clone()));
        }
        for cte in &stmt.ctes {
            if !recursive {
                ctes_in_scope.push(cte.name.clone());
            }
            if let Some(body) = cte.body.as_select() {
                self.check_select_relations(body, cat, ctes_in_scope)?;
            }
        }
        Ok(())
    }

    /// The first relation missing from the FROM of `stmt`, with the number
    /// of joins whose ON is analysed before it.
    fn missing_in_from(
        &self,
        stmt: &SelectStatement,
        cat: &spg_storage::Catalog,
        ctes_in_scope: &mut Vec<String>,
    ) -> Result<(), (usize, EngineError)> {
        let Some(from) = &stmt.from else {
            return Ok(());
        };
        if crate::replay_mode::older_release() {
            // a release before 9.2.0 looked up the names, then the queries
            // among them, then those of the ONs
            let tables = core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table));
            for t in tables.clone() {
                self.check_item_name(t, cat, ctes_in_scope)
                    .map_err(|e| (0, e))?;
            }
            for t in tables {
                self.check_item_relations(t, cat, ctes_in_scope)
                    .map_err(|e| (0, e))?;
            }
            return self
                .check_on_relations(&from.joins, cat, ctes_in_scope)
                .map_err(|e| (0, e));
        }
        self.check_item_relations(&from.primary, cat, ctes_in_scope)
            .map_err(|e| (0, e))?;
        for (i, join) in from.joins.iter().enumerate() {
            self.check_item_relations(&join.table, cat, ctes_in_scope)
                .map_err(|e| (i, e))?;
            self.check_on_relations(core::slice::from_ref(join), cat, ctes_in_scope)
                .map_err(|e| (i + 1, e))?;
        }
        Ok(())
    }

    fn check_on_relations(
        &self,
        joins: &[FromJoin],
        cat: &spg_storage::Catalog,
        ctes_in_scope: &mut Vec<String>,
    ) -> Result<(), EngineError> {
        let mut nested: Vec<&SelectStatement> = Vec::new();
        for on in joins.iter().filter_map(|j| j.on.as_ref()) {
            collect_nested_selects(on, &mut nested);
        }
        for sub in nested {
            self.check_select_relations(sub, cat, ctes_in_scope)?;
        }
        Ok(())
    }

    fn check_item_name(
        &self,
        t: &TableRef,
        cat: &spg_storage::Catalog,
        ctes_in_scope: &[String],
    ) -> Result<(), EngineError> {
        if t.kind() == spg_sql::ast::FromItemKind::Relation
            && !ctes_in_scope.iter().any(|c| c == &t.name)
            && !self.relation_resolves(cat, &t.name)
            && cat.view_written(&t.name, t.qualified).is_none()
        {
            return Err(EngineError::Storage(
                spg_storage::StorageError::TableNotFound {
                    name: t.name.clone(),
                },
            ));
        }
        Ok(())
    }

    fn check_item_relations(
        &self,
        t: &TableRef,
        cat: &spg_storage::Catalog,
        ctes_in_scope: &mut Vec<String>,
    ) -> Result<(), EngineError> {
        self.check_item_name(t, cat, ctes_in_scope)?;
        let mut nested: Vec<&SelectStatement> = Vec::new();
        collect_nested_selects_of_table(t, &mut nested);
        for sub in nested {
            self.check_select_relations(sub, cat, ctes_in_scope)?;
        }
        Ok(())
    }

    fn check_select_relations_inner(
        &self,
        stmt: &SelectStatement,
        cat: &spg_storage::Catalog,
        ctes_in_scope: &mut Vec<String>,
    ) -> Result<(), EngineError> {
        self.missing_in_from(stmt, cat, ctes_in_scope)
            .map_err(|(_, e)| e)?;
        let mut nested: Vec<&SelectStatement> = Vec::new();
        for item in &stmt.items {
            if let SelectItem::Expr { expr, .. } = item {
                collect_nested_selects(expr, &mut nested);
            }
        }
        for e in stmt
            .where_
            .iter()
            .chain(stmt.having.iter())
            .chain(stmt.group_by.iter().flatten())
            .chain(stmt.window_check_exprs.iter())
            .chain(stmt.order_by.iter().map(|o| &o.expr))
        {
            collect_nested_selects(e, &mut nested);
        }
        for sub in nested {
            self.check_select_relations(sub, cat, ctes_in_scope)?;
        }
        for (_, peer) in &stmt.unions {
            self.check_select_relations(peer, cat, ctes_in_scope)?;
        }
        Ok(())
    }
}
