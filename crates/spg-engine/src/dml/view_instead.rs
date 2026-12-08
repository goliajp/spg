//! An INSERT through a view that something other than its table answers:
//! an unconditional DO INSTEAD rule, whose commands run once per proposed
//! row with NEW its values, or an INSTEAD OF INSERT trigger.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::InsertStatement;
use spg_storage::{ColumnSchema, Row, StorageError, Value};

use crate::eval::EvalError;
use crate::{CancelToken, Engine, EngineError, QueryResult, triggers};

impl Engine {
    /// An INSERT through a view with an unconditional DO INSTEAD rule, which
    /// replaces it whether or not the view could be written through, as on
    /// PostgreSQL 18.6; `None` when there is no such rule.
    pub(super) fn insert_view_by_rules(
        &mut self,
        stmt: &InsertStatement,
    ) -> Result<Option<QueryResult>, EngineError> {
        if self.rule_rewrite_active || !self.active_catalog().has_view(&stmt.table) {
            return Ok(None);
        }
        let rules: Vec<spg_storage::RuleDef> = self
            .instead_command_rules(&stmt.table, "INSERT")
            .into_iter()
            .filter(|r| r.when_condition.is_empty())
            .collect();
        if rules.is_empty() {
            return Ok(None);
        }
        if stmt.returning.is_some() {
            return Err(crate::rules::rule_returning_error("INSERT", &stmt.table));
        }
        let cols = crate::describe::describe_view_columns(self.active_catalog(), &stmt.table);
        let proposed = self.view_insert_rows(stmt, &cols, CancelToken::none())?;
        let n = proposed.len();
        let rows: Vec<_> = proposed.into_iter().map(|r| (Some(r), None)).collect();
        self.run_also_rules(&rules, &cols, &rows, CancelToken::none())?;
        Ok(Some(QueryResult::CommandOk {
            affected: n,
            modified_catalog: self.catalog_change_is_committed(),
        }))
    }

    /// The rows an INSERT through a view proposes, over the view's columns
    /// `cols`: NULL where the statement leaves one out.
    fn view_insert_rows(
        &mut self,
        stmt: &InsertStatement,
        cols: &[ColumnSchema],
        cancel: CancelToken<'_>,
    ) -> Result<Vec<Row<'static>>, EngineError> {
        let sourced: Vec<Vec<Value<'static>>> = match &stmt.select_source {
            Some(sel) => match self.exec_select_cancel(sel, cancel)? {
                QueryResult::Rows { rows, .. } => rows.into_iter().map(|r| r.values).collect(),
                QueryResult::CommandOk { .. } => Vec::new(),
            },
            None => {
                let ctx = self.ev_ctx(&[], None);
                let empty = Row::new(Vec::new());
                let eval = |e| self.eval_expr_with_correlated(e, &empty, &ctx, cancel, None);
                let tuples = stmt.rows.iter();
                tuples
                    .map(|t| t.iter().map(eval).collect::<Result<Vec<_>, _>>())
                    .collect::<Result<_, _>>()?
            }
        };
        let slots: Vec<usize> = match &stmt.columns {
            Some(names) => names
                .iter()
                .map(|n| {
                    cols.iter().position(|c| &c.name == n).ok_or_else(|| {
                        EngineError::Eval(EvalError::ColumnNotFound {
                            token: spg_sql::ast::SrcToken::NONE,
                            name: n.clone(),
                        })
                    })
                })
                .collect::<Result<_, _>>()?,
            None => (0..cols.len()).collect(),
        };
        Ok(sourced
            .into_iter()
            .map(|vals| {
                let mut row = alloc::vec![Value::Null; cols.len()];
                for (at, v) in slots.iter().zip(vals) {
                    row[*at] = v;
                }
                Row::new(row)
            })
            .collect())
    }

    /// v7.39 (round 137) — INSERT through a view carrying an INSTEAD OF INSERT
    /// trigger: build a NEW row over the view's columns for each VALUES tuple and
    /// fire the trigger(s). The function body does the real write; no row is
    /// written to the view itself.
    pub(super) fn exec_insert_view_instead_of(
        &mut self,
        stmt: &spg_sql::ast::InsertStatement,
        triggers_list: Vec<(
            spg_storage::FunctionDef,
            alloc::string::String,
            alloc::string::String,
        )>,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let view_def = self
            .active_catalog()
            .view(&stmt.table)
            .cloned()
            .ok_or_else(|| {
                EngineError::Storage(StorageError::TableNotFound {
                    name: stmt.table.clone(),
                })
            })?;
        let body = match spg_sql::parser::parse_stored_statement(&view_def.body) {
            Ok(spg_sql::ast::Statement::Select(b)) => b,
            _ => {
                return Err(EngineError::Unsupported(
                    "INSTEAD OF: view body is not a SELECT".into(),
                ));
            }
        };
        let cols = self.view_output_columns(&body, &view_def.columns)?;
        let col_schemas: Vec<ColumnSchema> = cols
            .iter()
            .map(|(n, t)| ColumnSchema::new(n.clone(), *t, true))
            .collect();
        let trigger_cfg: Option<String> = self
            .sess()
            .session_params
            .get("default_text_search_config")
            .cloned();
        let mut deferred_all: Vec<triggers::DeferredEmbeddedStmt> = Vec::new();
        let trigger_reader = self.reader_for(&stmt.table, triggers_list.iter().map(|(fd, ..)| fd));
        let mut raised_notices: Vec<(crate::NoticeSeverity, alloc::string::String)> = Vec::new();
        let mut returned: Vec<Row<'static>> = Vec::new();
        let mut affected = 0usize;
        for proposed in self.view_insert_rows(stmt, &col_schemas, cancel)? {
            // The row RETURNING projects over is the one the trigger returns
            // (chained through multiple INSTEAD OF triggers); RETURN NULL skips.
            let mut current = proposed;
            let mut skipped = false;
            for (fd, _when, tgname) in &triggers_list {
                let raise_sink = triggers::NoticeSink::default();
                let fired = triggers::fire_row_trigger_reading(
                    fd,
                    (Some(current.clone()), None),
                    &stmt.table,
                    &col_schemas,
                    &[],
                    trigger_cfg.as_deref(),
                    false,
                    &triggers::TgMeta {
                        op: "INSERT",
                        name: tgname,
                        level: "ROW",
                        depth: self.firing_depth(),
                    },
                    Some(&raise_sink),
                    trigger_reader.as_ref(),
                );
                raised_notices.extend(raise_sink.into_inner());
                let (outcome, deferred) =
                    fired.map_err(|e| crate::triggers::trigger_error_to_engine(e))?;
                deferred_all.extend(deferred);
                match outcome {
                    triggers::TriggerOutcome::Row(r) => current = r,
                    triggers::TriggerOutcome::Skip => {
                        skipped = true;
                        break;
                    }
                }
            }
            if !skipped {
                returned.push(current);
                affected += 1;
            }
        }
        self.queue_raised(raised_notices);
        self.execute_deferred_trigger_stmts(deferred_all, cancel)?;
        if let Some(items) = &stmt.returning {
            return self.project_instead_of_returning(items, &stmt.table, &col_schemas, &returned);
        }
        Ok(QueryResult::CommandOk {
            affected,
            modified_catalog: true,
        })
    }
}
