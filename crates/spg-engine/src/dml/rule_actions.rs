//! An UPDATE or DELETE whose table has rules with commands, run as
//! PostgreSQL 18.6 runs it: every rule's command, ALSO or INSTEAD, in rule
//! name order over the rows the statement as written matches (each rule's
//! own WHERE picking among them), then the statement itself unless an
//! unconditional INSTEAD rule (NOTHING or a command) replaced it. A
//! conditional INSTEAD rule only takes its rows from the statement, never
//! from another rule's command.

use alloc::vec::Vec;

use spg_sql::ast::{DeleteStatement, UpdateStatement};
use spg_storage::{ColumnSchema, Row, RuleDef};

use super::ViewCheck;
use crate::eval::EvalError;
use crate::{CancelToken, Engine, EngineError, QueryResult};

type Images = (Option<Row<'static>>, Option<Row<'static>>);

impl Engine {
    /// The rules on `(table, event)` that carry a command, in name order.
    pub(super) fn rule_actions(&self, table: &str, event: &str) -> Vec<RuleDef> {
        self.snapshot_rules(table, event)
            .into_iter()
            .filter(|r| !r.commands.is_empty())
            .collect()
    }

    /// Whether an unconditional INSTEAD rule replaces the statement.
    pub(super) fn statement_replaced(&self, table: &str, event: &str) -> bool {
        self.snapshot_rules(table, event)
            .iter()
            .any(|r| r.instead && r.when_condition.is_empty())
    }

    /// `written` is the DELETE as the caller wrote it, `own` the same with
    /// the rows conditional INSTEAD rules take already removed.
    pub(super) fn exec_delete_with_rules(
        &mut self,
        written: &DeleteStatement,
        own: &DeleteStatement,
        actions: &[RuleDef],
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let replaced = self.statement_replaced(&written.table, "DELETE");
        if replaced && written.returning.is_some() {
            return Err(crate::rules::rule_returning_error("DELETE", &written.table));
        }
        let (columns, old_rows) =
            self.scan_relation_rows(&written.table, &written.where_, cancel)?;
        let rows: Vec<Images> = old_rows.into_iter().map(|r| (None, Some(r))).collect();
        let affected =
            self.run_rules_ahead(|e| e.run_also_rules(actions, &columns, &rows, cancel))?;
        if replaced {
            return Ok(QueryResult::CommandOk {
                affected,
                modified_catalog: self.catalog_change_is_committed(),
            });
        }
        self.rule_rewrite_active = true;
        let res = self.exec_delete_cancel(own, cancel);
        self.rule_rewrite_active = false;
        res
    }

    /// The UPDATE form of [`Engine::exec_delete_with_rules`]; NEW is each
    /// row with the SET list applied.
    pub(super) fn exec_update_with_rules(
        &mut self,
        written: &UpdateStatement,
        own: &UpdateStatement,
        actions: &[RuleDef],
        view_check: Option<ViewCheck>,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let replaced = self.statement_replaced(&written.table, "UPDATE");
        if replaced && written.returning.is_some() {
            return Err(crate::rules::rule_returning_error("UPDATE", &written.table));
        }
        let (columns, pairs) = self.update_images(written, cancel)?;
        let affected =
            self.run_rules_ahead(|e| e.run_also_rules(actions, &columns, &pairs, cancel))?;
        if replaced {
            return Ok(QueryResult::CommandOk {
                affected,
                modified_catalog: self.catalog_change_is_committed(),
            });
        }
        self.rule_rewrite_active = true;
        let res = self.exec_update_cancel_inner(own, view_check, cancel);
        self.rule_rewrite_active = false;
        res
    }

    /// The `(NEW, OLD)` image of every row `stmt` matches.
    fn update_images(
        &mut self,
        stmt: &UpdateStatement,
        cancel: CancelToken<'_>,
    ) -> Result<(Vec<ColumnSchema>, Vec<Images>), EngineError> {
        let (columns, old_rows) = self.scan_relation_rows(&stmt.table, &stmt.where_, cancel)?;
        let mut pairs: Vec<Images> = Vec::with_capacity(old_rows.len());
        let ctx = self.ev_ctx(&columns, Some(&stmt.table));
        for old in &old_rows {
            let mut new_vals = old.values.clone();
            for (col, expr) in &stmt.assignments {
                let pos = columns.iter().position(|c| &c.name == col).ok_or_else(|| {
                    EngineError::Eval(EvalError::ColumnNotFound {
                        token: spg_sql::ast::SrcToken::NONE,
                        name: col.clone(),
                    })
                })?;
                new_vals[pos] = self.eval_expr_with_correlated(expr, old, &ctx, cancel, None)?;
            }
            pairs.push((Some(Row::new(new_vals)), Some(old.clone())));
        }
        drop(ctx);
        Ok((columns, pairs))
    }
}
