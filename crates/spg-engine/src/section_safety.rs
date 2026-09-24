//! 9.2.0 — which statements may run in a read section.
//!
//! A statement inside an open transaction works on its transaction's own
//! catalog; other connections' statements can run next to it, sharing the
//! committed database read-only. That holds only for a statement that
//! writes nothing BUT its transaction's catalog. Most do. What does not:
//!
//! - a sequence (`nextval`, `setval`, a `nextval` default, an identity or
//!   auto-increment column): the counter lives in the committed catalog,
//!   outside any transaction, as PostgreSQL's does;
//! - `set_config`, the large-object calls and the replication-slot calls,
//!   which record what they did in the committed database;
//! - a trigger, a rule or a user-defined function, which can do any of the
//!   above;
//! - an incrementally maintained materialized view over the table, whose
//!   delta buffer is the committed database's;
//! - a write that cascades through a foreign key or routes into a
//!   partition, where the tables it reaches are not the one it names;
//! - DDL, COPY, MERGE, EXPLAIN (ANALYZE runs the statement), transaction
//!   control.
//!
//! The engine decides before the statement does anything and answers
//! [`crate::EngineError::NeedsWriteSection`] for these; the host runs it
//! again in a write section, where it behaves exactly as before 9.2.0.

use spg_sql::ast::{Expr, Statement};

use crate::transaction::{TxStmtClass, classify_stmt_for_tx};

impl crate::Engine {
    /// May `stmt` run while other statements share the committed database?
    /// `stmt` is only read; it is `&mut` because the expression walkers
    /// are.
    pub(crate) fn runs_in_a_read_section(&self, stmt: &mut Statement) -> bool {
        let tables = match classify_stmt_for_tx(stmt) {
            // EXPLAIN is classed read-only for the rebase, but ANALYZE
            // runs the statement it explains.
            TxStmtClass::ReadOnly if matches!(stmt, Statement::Explain { .. }) => return false,
            TxStmtClass::ReadOnly => alloc::vec::Vec::new(),
            TxStmtClass::Dml(tables) => tables,
            TxStmtClass::TxControl | TxStmtClass::Other => return false,
        };
        let inserts = matches!(stmt, Statement::Insert(_));
        if !tables
            .iter()
            .all(|t| self.table_writes_stay_in_the_transaction(t, inserts))
        {
            return false;
        }
        !self.statement_calls_a_writer(stmt)
    }

    fn table_writes_stay_in_the_transaction(&self, table: &str, inserts: bool) -> bool {
        let cat = self.active_catalog();
        let Some(t) = cat.get(table) else {
            // Not a table this transaction can see (a view, a typo): let
            // the write section answer it as it always did.
            return false;
        };
        let stored = t.schema().name.as_str();
        if cat.triggers().iter().any(|tr| tr.table == stored)
            || cat.rules().iter().any(|r| r.table == stored)
            || self
                .world
                .matview_maintainable
                .values()
                .any(|base| base == stored)
            || crate::partition::has_children(cat, stored)
            || t.schema().partition_role.is_some()
        {
            return false;
        }
        if inserts
            && t.schema().columns.iter().any(|c| {
                c.auto_increment
                    || c.identity.is_some()
                    || c.default_text
                        .as_deref()
                        .is_some_and(|d| d.to_ascii_lowercase().contains("nextval("))
            })
        {
            return false;
        }
        // A cascading or nulling foreign key reaches another table.
        !cat.iter_tables().any(|child| {
            child.schema().foreign_keys.iter().any(|fk| {
                fk.parent_table == stored
                    && !(matches!(
                        fk.on_delete,
                        spg_storage::FkAction::NoAction | spg_storage::FkAction::Restrict
                    ) && matches!(
                        fk.on_update,
                        spg_storage::FkAction::NoAction | spg_storage::FkAction::Restrict
                    ))
            })
        })
    }

    /// Whether any expression of `stmt` calls a user-defined function or a
    /// built-in that writes the committed database.
    fn statement_calls_a_writer(&self, stmt: &mut Statement) -> bool {
        let found = core::cell::Cell::new(false);
        let mut on_expr = |e: &mut Expr| -> Result<(), crate::EngineError> {
            self.expr_calls_a_writer(e, &found);
            Ok(())
        };
        let walked = match stmt {
            Statement::Select(s) => crate::substitute::walk_select_exprs_mut(s, &mut on_expr),
            Statement::Insert(i) => crate::substitute::walk_insert_exprs_mut(i, &mut on_expr),
            Statement::Update(u) => crate::substitute::walk_update_exprs_mut(u, &mut on_expr),
            Statement::Delete(d) => crate::substitute::walk_delete_exprs_mut(d, &mut on_expr),
            // SET / SHOW / an empty statement carry no calls that write.
            _ => Ok(()),
        };
        // A walker cannot fail with our callback; if one did, be safe.
        found.get() || walked.is_err()
    }

    fn expr_calls_a_writer(&self, e: &mut Expr, found: &core::cell::Cell<bool>) {
        let _ = e.for_each_node_mut::<crate::EngineError>(
            &mut |node| {
                if let Expr::FunctionCall { name, .. } = node
                    && self.function_writes(name)
                {
                    found.set(true);
                }
                Ok(())
            },
            &mut |sub| {
                crate::substitute::walk_select_exprs_mut(sub, &mut |inner| {
                    self.expr_calls_a_writer(inner, found);
                    Ok(())
                })
            },
        );
    }

    fn function_writes(&self, name: &str) -> bool {
        let bare = spg_sql::namespace::bare_of(name).to_ascii_lowercase();
        crate::sequence::LOGGED_CALL_NEEDLES.iter().any(|needle| {
            needle
                .strip_suffix(b"(")
                .is_some_and(|n| n.eq_ignore_ascii_case(bare.as_bytes()))
        }) || self
            .active_catalog()
            .functions()
            .values()
            .any(|f| spg_sql::namespace::bare_of(&f.name).eq_ignore_ascii_case(&bare))
    }
}
