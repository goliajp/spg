//! The user types a statement's casts name, bound for this execution.
//!
//! `'a'::e` names whichever `e` the search path reaches now, and `::fs.e`
//! fs's. Every reader of a cast target looks its name up by the stored
//! key, the same key a column records, so the written name is replaced
//! by that key before the statement runs. A prepared statement is bound
//! at each execution, the path in force then deciding.

use spg_sql::ast::{CastTarget, Expr, Statement};

use crate::{Engine, EngineError, QueryResult};

impl Engine {
    /// The stored key of the user type a written name reaches, or the
    /// name itself for the caller to report as missing.
    pub(crate) fn type_key(&self, written: &str) -> alloc::string::String {
        self.active_catalog()
            .user_type_key(written)
            .unwrap_or_else(|| alloc::string::String::from(written))
    }

    /// `ALTER TYPE … RENAME VALUE`.
    pub(crate) fn exec_rename_enum_value(
        &mut self,
        written: &str,
        old: &str,
        new: &str,
    ) -> Result<QueryResult, EngineError> {
        let key = self.type_key(written);
        self.require_type_owner(&key, written)?;
        self.active_catalog_mut()
            .rename_enum_value(&key, old, new)
            .map_err(EngineError::Storage)?;
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: self.catalog_change_is_committed(),
        })
    }

    /// `ALTER TYPE … ADD VALUE`.
    pub(crate) fn exec_add_enum_value(
        &mut self,
        written: &str,
        label: &str,
        if_not_exists: bool,
        position: Option<(bool, alloc::string::String)>,
    ) -> Result<QueryResult, EngineError> {
        let key = self.type_key(written);
        self.require_type_owner(&key, written)?;
        let added = self
            .active_catalog_mut()
            .add_enum_value(&key, label, if_not_exists, position)
            .map_err(EngineError::Storage)?;
        if !added {
            self.notice(alloc::format!(
                "enum label \"{label}\" already exists, skipping"
            ));
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: added,
        })
    }

    pub(crate) fn bind_type_names(&self, stmt: &mut Statement) {
        let cat = self.active_catalog();
        if cat.enum_types().is_empty()
            && cat.composite_types().is_empty()
            && cat.domain_types().is_empty()
        {
            return;
        }
        let mut bind = |e: &mut Expr| bind_casts(e, cat);
        let _ = match stmt {
            Statement::Select(q) => crate::substitute::walk_select_exprs_mut(q, &mut bind),
            Statement::Insert(i) => crate::substitute::walk_insert_exprs_mut(i, &mut bind),
            Statement::Update(u) => crate::substitute::walk_update_exprs_mut(u, &mut bind),
            Statement::Delete(d) => crate::substitute::walk_delete_exprs_mut(d, &mut bind),
            Statement::Merge(m) => crate::substitute::walk_merge_exprs_mut(m, &mut bind),
            _ => Ok(()),
        };
    }
}

fn bind_casts(e: &mut Expr, cat: &spg_storage::Catalog) -> Result<(), EngineError> {
    e.for_each_node_mut(
        &mut |n| {
            if let Expr::Cast {
                target: CastTarget::Named(name),
                ..
            } = n
                && let Some(key) = cat.user_type_key(name)
            {
                *name = key;
            }
            Ok(())
        },
        &mut |sub| {
            crate::substitute::walk_select_exprs_mut(sub, &mut |inner| bind_casts(inner, cat))
        },
    )
}
