//! The subqueries a PL/pgSQL block's expressions reach, resolved before
//! the interpreter runs it: its evaluator errors on unresolved ones.

use crate::{CancelToken, Engine, EngineError};

impl Engine {
    /// v7.16.2 — resolve every subquery inside a PlPgSqlBlock's
    /// expression slots so the downstream trigger-flavoured
    /// evaluator (which expects pre-resolved Expr::Literal /
    /// Binary chains) doesn't trip on raw Exists/ScalarSubquery
    /// nodes. Walks IF conditions, Assign values, RAISE args.
    /// EmbeddedSql statements re-enter the engine for execution
    /// later so their subqueries get the normal SELECT-side
    /// resolution.
    pub(crate) fn resolve_plpgsql_block_subqueries(
        &self,
        block: &mut spg_sql::ast::PlPgSqlBlock,
        cancel: CancelToken<'_>,
    ) -> Result<(), EngineError> {
        for d in &mut block.declarations {
            if let Some(e) = &mut d.default {
                self.resolve_expr_subqueries(e, cancel)?;
            }
        }
        self.resolve_plpgsql_stmts_subqueries(&mut block.statements, cancel)?;
        // 9.0.0 — and the handler bodies, which this walker skipped: a
        // subquery inside `EXCEPTION WHEN others THEN x := (SELECT …)`
        // reached the trigger-flavoured evaluator unresolved.
        for h in &mut block.exception_handlers {
            self.resolve_plpgsql_stmts_subqueries(&mut h.body, cancel)?;
        }
        Ok(())
    }

    fn resolve_plpgsql_stmts_subqueries(
        &self,
        stmts: &mut [spg_sql::ast::PlPgSqlStmt],
        cancel: CancelToken<'_>,
    ) -> Result<(), EngineError> {
        use spg_sql::ast::PlPgSqlStmtKind;
        for stmt in stmts {
            match &mut stmt.kind {
                PlPgSqlStmtKind::Block(b) => {
                    self.resolve_plpgsql_block_subqueries(b, cancel)?;
                }
                PlPgSqlStmtKind::Assign { value, .. } => {
                    self.resolve_expr_subqueries(value, cancel)?;
                }
                PlPgSqlStmtKind::Return(spg_sql::ast::ReturnTarget::Expr(e)) => {
                    self.resolve_expr_subqueries(e, cancel)?;
                }
                PlPgSqlStmtKind::Return(_) => {}
                // v7.39 (read01 round 66) — the set-building statements.
                PlPgSqlStmtKind::ReturnNext(e) => {
                    self.resolve_expr_subqueries(e, cancel)?;
                }
                PlPgSqlStmtKind::ReturnQuery(_) => {}
                PlPgSqlStmtKind::ReturnQueryExecute { sql } => {
                    self.resolve_expr_subqueries(sql, cancel)?;
                }
                PlPgSqlStmtKind::If {
                    branches,
                    else_branch,
                } => {
                    for (cond, body) in branches.iter_mut() {
                        self.resolve_expr_subqueries(cond, cancel)?;
                        self.resolve_plpgsql_stmts_subqueries(body, cancel)?;
                    }
                    self.resolve_plpgsql_stmts_subqueries(else_branch, cancel)?;
                }
                PlPgSqlStmtKind::Case { .. } => {}
                PlPgSqlStmtKind::Raise { args, .. } => {
                    for a in args {
                        self.resolve_expr_subqueries(a, cancel)?;
                    }
                }
                PlPgSqlStmtKind::Assert { condition, message } => {
                    self.resolve_expr_subqueries(condition, cancel)?;
                    if let Some(m) = message {
                        self.resolve_expr_subqueries(m, cancel)?;
                    }
                }
                PlPgSqlStmtKind::While {
                    condition, body, ..
                } => {
                    self.resolve_expr_subqueries(condition, cancel)?;
                    self.resolve_plpgsql_stmts_subqueries(body, cancel)?;
                }
                PlPgSqlStmtKind::ForRange {
                    start, end, body, ..
                } => {
                    self.resolve_expr_subqueries(start, cancel)?;
                    self.resolve_expr_subqueries(end, cancel)?;
                    self.resolve_plpgsql_stmts_subqueries(body, cancel)?;
                }
                PlPgSqlStmtKind::Loop { body, .. } => {
                    self.resolve_plpgsql_stmts_subqueries(body, cancel)?;
                }
                PlPgSqlStmtKind::Exit { when, label } => {
                    if let Some(cond) = when {
                        self.resolve_expr_subqueries(cond, cancel)?;
                    }
                }
                PlPgSqlStmtKind::Continue { when, label } => {
                    if let Some(cond) = when {
                        self.resolve_expr_subqueries(cond, cancel)?;
                    }
                }
                PlPgSqlStmtKind::ExecuteDynamic { sql } => {
                    self.resolve_expr_subqueries(sql, cancel)?;
                }
                PlPgSqlStmtKind::ForQuery { query, body, .. } => {
                    self.resolve_select_subqueries(query, cancel)?;
                    self.resolve_plpgsql_stmts_subqueries(body, cancel)?;
                }
                PlPgSqlStmtKind::ForExecute { sql_expr, body, .. } => {
                    self.resolve_expr_subqueries(sql_expr, cancel)?;
                    self.resolve_plpgsql_stmts_subqueries(body, cancel)?;
                }
                PlPgSqlStmtKind::EmbeddedSql(_) => {
                    // Embedded SQL goes back through execute_stmt
                    // _with_cancel which runs the SELECT-side
                    // resolver itself; nothing to do here.
                }
                PlPgSqlStmtKind::SelectInto { body, .. } => {
                    // SELECT INTO runs through Engine::execute
                    // when reached, so subquery resolution
                    // happens via the normal SELECT-side path.
                    // Still walk for nested subqueries inside
                    // the SELECT body so eval doesn't trip.
                    self.resolve_select_subqueries(body, cancel)?;
                }
            }
        }
        Ok(())
    }
}
