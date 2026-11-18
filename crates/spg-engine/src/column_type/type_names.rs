//! The user types a statement's casts name, bound for this execution.
//!
//! `'a'::e` names whichever `e` the search path reaches now, and `::fs.e`
//! fs's. Every reader of a cast target looks its name up by the stored
//! key, the same key a column records, so the written name is replaced
//! by that key before the statement runs. A prepared statement is bound
//! at each execution, the path in force then deciding.

use alloc::borrow::Cow;

use spg_sql::ast::{CastTarget, Expr, SelectStatement, Statement};

use crate::{Engine, EngineError, QueryResult};

impl Engine {
    /// The stored key of the user type a written name reaches, or a key
    /// no type has for the caller to report as missing.
    pub(crate) fn type_key(&self, written: &str) -> alloc::string::String {
        self.active_catalog()
            .user_type_key(written)
            .unwrap_or_else(|| spg_sql::namespace::unreached_key(written))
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

    /// This execution's rewrites of a statement it owns: constant casts
    /// to timestamptz folded in the session zone, user types bound.
    pub(crate) fn rewrite_for_run(&self, stmt: &mut Statement) {
        self.fold_zone_casts(stmt);
        self.bind_type_names(stmt);
        if let Statement::Select(q) = stmt {
            self.bind_vector_literals(q);
        }
    }

    /// The same for a prepared SELECT shared between executions, copied
    /// only when there is something to rewrite.
    pub(crate) fn run_ready<'s>(&self, s: &'s SelectStatement) -> Cow<'s, SelectStatement> {
        let folded = self.zone_folded(s);
        let vectors = super::vector_literals::may_bind(s);
        if !self.holds_user_types() && !vectors {
            return folded;
        }
        let mut owned = folded.into_owned();
        let cat = self.active_catalog();
        let _ = crate::substitute::walk_select_exprs_mut(&mut owned, &mut |e| bind_casts(e, cat));
        if vectors {
            self.bind_vector_literals(&mut owned);
        }
        Cow::Owned(owned)
    }

    fn holds_user_types(&self) -> bool {
        let cat = self.active_catalog();
        !(cat.enum_types().is_empty()
            && cat.composite_types().is_empty()
            && cat.domain_types().is_empty())
    }

    fn bind_type_names(&self, stmt: &mut Statement) {
        if !self.holds_user_types() {
            return;
        }
        let cat = self.active_catalog();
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
                // a key the path reaches some other type by keeps its schema,
                // so reading it again reaches the same type
                let bare = spg_sql::namespace::bare_of(&key);
                *name = if cat.user_type_key(bare).as_deref() == Some(key.as_str()) {
                    key
                } else {
                    spg_sql::namespace::written_key(&key)
                };
            }
            Ok(())
        },
        &mut |sub| {
            crate::substitute::walk_select_exprs_mut(sub, &mut |inner| bind_casts(inner, cat))
        },
    )
}
