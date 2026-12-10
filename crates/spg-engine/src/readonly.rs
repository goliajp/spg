//! Read-only execution: the live read path (`execute_readonly`, taken by the server under a read
//! lock so SELECTs run in parallel) and the snapshot path (against a `CatalogSnapshot`, borrowing
//! no engine). Both refuse DDL/DML with `WriteRequired` and route SELECT / SHOW / EXPLAIN to the
//! write path's handlers.

use alloc::vec::Vec;

use spg_sql::ast::Statement;
use spg_sql::parser::{self, ParseError};
use spg_storage::{ColumnSchema, Value};

use crate::describe;
use crate::{
    CancelToken, CatalogSnapshot, Engine, EngineError, QueryResult, expand_group_by_all, reorder,
    resolve_order_by_position, rewrite_clock_calls, substitute_placeholders,
};

/// A SELECT prepared for the streaming read path, and whether preparing it
/// folded a clock call: a folded statement holds an instant, so a cache
/// keyed by SQL text must not keep it.
#[derive(Debug, Clone)]
pub struct PreparedSelect {
    pub stmt: spg_sql::ast::SelectStatement,
    pub clock_folded: bool,
    /// Whether a name was read as a column or as a function by the
    /// functions there are now (`f(t)`, `t.f`), or two FROM names apart by
    /// the search path: a host's cache may not keep it.
    pub depends_on_functions: bool,
}

impl Engine {
    /// What a streamed SELECT owes before its first row — its table locks,
    /// its privileges, then `validate_before_scan` — in one list for every
    /// entry point whose shortcuts run below `exec_select_cancel` and its gate.
    pub(crate) fn gate_streamed_select(
        &self,
        s: &spg_sql::ast::SelectStatement,
    ) -> Result<(), EngineError> {
        self.take_select_locks(s)?;
        self.acl_check_select(s)?;
        self.validate_before_scan(s)
    }

    /// `execute_readonly` against a `CatalogSnapshot`, without an `Engine`
    /// borrow alongside it; DDL and DML are refused the same way.
    pub fn execute_readonly_on_snapshot(
        snapshot: &CatalogSnapshot,
        sql: &str,
    ) -> Result<QueryResult, EngineError> {
        Self::execute_readonly_on_snapshot_with_cancel(snapshot, sql, CancelToken::none())
    }

    /// v7.11.1 — `execute_readonly_on_snapshot` with cooperative
    /// cancellation. Builds a transient `Engine` over the snapshot
    /// state, runs `execute_readonly_with_cancel`, drops. The
    /// transient engine is cheap to construct (no I/O; everything
    /// is just struct moves) and lets the existing read path stay
    /// untouched.
    pub fn execute_readonly_on_snapshot_with_cancel(
        snapshot: &CatalogSnapshot,
        sql: &str,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let transient = Engine {
            world: crate::world::WorldRef::Owned(crate::world::World {
                catalog: snapshot.catalog.clone(),
                statistics: snapshot.statistics.clone(),
                ..crate::world::World::default()
            }),
            clock: snapshot.clock,
            max_query_rows: snapshot.max_query_rows,
            ..Engine::default()
        };
        transient.execute_readonly_with_cancel(sql, cancel)
    }

    /// A prepared `Statement` with `params`, read-only against a snapshot,
    /// with no `Engine` borrow (a write is `WriteRequired`). A snapshot
    /// that drifted from the one it was prepared against answers the
    /// ordinary error; re-preparing is the caller's choice.
    pub fn execute_readonly_prepared_on_snapshot(
        snapshot: &CatalogSnapshot,
        stmt: Statement,
        params: &[Value<'static>],
    ) -> Result<QueryResult, EngineError> {
        Self::execute_readonly_prepared_on_snapshot_with_cancel(
            snapshot,
            stmt,
            params,
            CancelToken::none(),
        )
    }

    /// v7.18 — cancellable variant of
    /// [`Engine::execute_readonly_prepared_on_snapshot`].
    pub fn execute_readonly_prepared_on_snapshot_with_cancel(
        snapshot: &CatalogSnapshot,
        mut stmt: Statement,
        params: &[Value<'static>],
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        cancel.check()?;
        substitute_placeholders(&mut stmt, params)?;
        let transient = Engine {
            world: crate::world::WorldRef::Owned(crate::world::World {
                catalog: snapshot.catalog.clone(),
                statistics: snapshot.statistics.clone(),
                ..crate::world::World::default()
            }),
            clock: snapshot.clock,
            max_query_rows: snapshot.max_query_rows,
            ..Engine::default()
        };
        // 9.2.0 — fold what the parameters made constant; see
        // `Engine::execute_prepared_in_as`.
        transient.fold_constants(&mut stmt);
        transient.execute_readonly_stmt_with_cancel(stmt, cancel)
    }

    /// v7.18 — describe a prepared `Statement` against a
    /// `CatalogSnapshot`. Same `(parameter_oids, output_columns)`
    /// shape as [`Engine::describe_prepared`]; resolves names
    /// against the snapshot's catalog instead of `self`. Pure
    /// function — no engine state read.
    pub fn describe_prepared_on_snapshot(
        snapshot: &CatalogSnapshot,
        stmt: &Statement,
    ) -> (Vec<u32>, Vec<ColumnSchema>) {
        describe::describe_prepared(stmt, &snapshot.catalog)
    }

    /// Whether `sql` parses to a read-only statement. A parse error answers
    /// `false`, so the writer path reports it as it always does.
    #[must_use]
    pub fn is_readonly_sql(sql: &str) -> bool {
        parser::parse_statement_with(sql, spg_sql::lexer::Dialect::PG)
            .as_ref()
            .map(spg_sql::ast::Statement::is_readonly)
            .unwrap_or(false)
    }

    /// [`Engine::prepare`] against a snapshot, without the writer lock.
    ///
    /// # Errors
    /// [`ParseError`] from the parser; the schema is checked at execute.
    pub fn prepare_on_snapshot(
        snapshot: &CatalogSnapshot,
        sql: &str,
    ) -> Result<Statement, ParseError> {
        let mut stmt = parser::parse_statement_with(sql, spg_sql::lexer::Dialect::PG)?;
        let now_micros = snapshot.clock.map(|f| f());
        // A snapshot carries no session, so PG's reading — the stricter one — is the honest default
        // here. A snapshot carries no session, so there is no zone to read the local-clock family
        // in — UTC, as before.
        rewrite_clock_calls(&mut stmt, now_micros, false, 0);
        if let Statement::Select(s) = &mut stmt {
            expand_group_by_all(s);
            resolve_order_by_position(s);
            reorder::reorder_joins(s, &snapshot.catalog, &snapshot.statistics);
        }
        Ok(stmt)
    }

    /// **v4.0 concurrency**: this is the entry point the server takes
    /// under an `RwLock::read()` so multiple `SELECT` clients run in
    /// parallel without serialising on a single mutex.
    pub fn execute_readonly(&self, sql: &str) -> Result<QueryResult, EngineError> {
        self.execute_readonly_with_cancel(sql, CancelToken::none())
    }

    /// The statement, and whether the search path read two of its FROM
    /// names apart (`Engine::refuse_duplicate_names`).
    fn parse_for_streaming(&self, sql: &str) -> Result<(Statement, bool), EngineError> {
        let (stmt, notices) = self.parse_leaving_collations(sql, true)?;
        if !notices.is_empty() {
            // The canonical path delivers diagnostics from parsing before executing rows.
            return Err(EngineError::NeedsWriteSection);
        }
        let by_path = self.refuse_duplicate_names(&stmt)?;
        Ok((stmt, by_path))
    }

    /// A SELECT parsed and pre-passed for a caller's statement cache;
    /// `clock_folded` says it holds this run's instant and may not be
    /// cached. Constant casts to timestamptz stay unfolded here: each run
    /// folds them in its session zone (`Engine::zone_folded`).
    pub fn prepare_select_streaming(&self, sql: &str) -> Result<PreparedSelect, EngineError> {
        let (mut stmt, by_path) = self.parse_for_streaming(sql)?;
        // r1043 — the shared pre-pass. This was the third copy of the
        // list; see `Engine::preprocess`.
        let clock_folded = self.fold_clock_calls(&mut stmt);
        let depends_on_functions = self.preprocess_rest(&mut stmt) || by_path;
        let Statement::Select(s) = stmt else {
            return Err(EngineError::Unsupported(
                "prepare_select_streaming: not a SELECT".into(),
            ));
        };
        Ok(PreparedSelect {
            stmt: s,
            clock_folded,
            depends_on_functions,
        })
    }

    /// A prepared SELECT's whole result, for a shape the engine
    /// materialises anyway, where a per-row emit closure costs for nothing.
    pub fn execute_readonly_select_prepared(
        &self,
        s: &spg_sql::ast::SelectStatement,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        self.execute_readonly_select_prepared_by_row(s, cancel)
            .map(|(result, _)| result)
    }

    /// The same, with the notices held back for a host that sends each one
    /// ahead of its row: `RowNotices::before_row` releases them.
    pub fn execute_readonly_select_prepared_by_row(
        &self,
        s: &spg_sql::ast::SelectStatement,
        cancel: CancelToken<'_>,
    ) -> Result<(QueryResult, crate::row_notices::RowNotices<'_>), EngineError> {
        cancel.check()?;
        self.install_statement_names();
        let _stmt_clock = self.begin_statement();
        let s = &*self.run_ready(s);
        let s = &*self.counts_resolved(s, cancel)?;
        self.arm_row_marks(s);
        let result = self.exec_select_cancel(s, cancel)?;
        let rows = match &result {
            QueryResult::Rows { rows, .. } => rows.len(),
            _ => 0,
        };
        Ok((result, self.row_notices(s, rows)))
    }

    /// A streamed SELECT whose per-row scratch lives in the caller's
    /// arena: the scalar-subquery shape emits each row from it without a
    /// materialised result; any other shape is materialised and emitted.
    pub fn execute_readonly_select_with_arena<'a, F>(
        &self,
        s: &spg_sql::ast::SelectStatement,
        cancel: CancelToken<'_>,
        arena: &'a bumpalo::Bump,
        mut emit: F,
    ) -> Result<(Vec<spg_storage::ColumnSchema>, usize), EngineError>
    where
        F: FnMut(
            &[spg_storage::ColumnSchema],
            &[spg_storage::Value<'a>],
        ) -> Result<(), EngineError>,
    {
        cancel.check()?;
        self.install_statement_names();
        // one clock reading for this statement (`Engine::begin_statement`)
        let _stmt_clock = self.begin_statement();
        let s = &*self.run_ready(s);
        let s = &*self.counts_resolved(s, cancel)?;
        // this path can short-circuit straight into the scalarsq streaming executor
        self.gate_streamed_select(s)?;
        // a subquery's aggregate of `s`'s columns aggregates `s` into one row
        if crate::scalarsq_streaming::is_scalarsq_streaming_shape(s)
            && crate::aggregate::outer_aggregates::grouped_by_subquery(s, self.scope_names())
                .is_none()
        {
            return self.exec_scalarsq_streaming(s, cancel, arena, emit);
        }
        let QueryResult::Rows { columns, rows } = self.exec_select_cancel(s, cancel)? else {
            return Err(EngineError::Unsupported(
                "execute_readonly_select_with_arena fallback got a non-Rows result".into(),
            ));
        };
        for (i, row) in rows.iter().enumerate() {
            // v7.37 (round 824) — the fourth copy of this loop, and the fourth one missing a
            // cancellation check. It cannot share `emit_materialised` because its consumer takes
            // columns and values rather than a `StreamItem`, but it owes the same guarantee:
            // `SELECT id + 0 FROM big` lands here, and under a 120ms timeout it delivered all
            // 200000 rows in 400ms.
            if i.is_multiple_of(256) {
                cancel.check()?;
            }
            // `&[Value<'static>]` satisfies `&[Value<'a>]` via
            // covariance of `Cow<'a, str>` in `'a`.
            emit(&columns, &row.values)?;
        }
        let n = rows.len();
        Ok((columns, n))
    }

    pub fn execute_readonly_select_streaming_prepared<F>(
        &self,
        s: &spg_sql::ast::SelectStatement,
        cancel: CancelToken<'_>,
        emit: F,
    ) -> Result<usize, EngineError>
    where
        F: FnMut(crate::StreamItem<'_>) -> Result<(), EngineError>,
    {
        let r = self.execute_readonly_select_streaming_prepared_attempt(s, cancel, emit);
        self.advisory_after_read_attempt(&r, true);
        r
    }

    fn execute_readonly_select_streaming_prepared_attempt<F>(
        &self,
        s: &spg_sql::ast::SelectStatement,
        cancel: CancelToken<'_>,
        mut emit: F,
    ) -> Result<usize, EngineError>
    where
        F: FnMut(crate::StreamItem<'_>) -> Result<(), EngineError>,
    {
        cancel.check()?;
        self.install_statement_names();
        // one clock reading for this statement (`Engine::begin_statement`)
        let _stmt_clock = self.begin_statement();
        let s = &*self.run_ready(s);
        if self.read_calls_changing_function(s) {
            return Err(EngineError::NeedsWriteSection);
        }
        let s = &*self.counts_resolved(s, cancel)?;
        // the joined-streaming shortcut runs below `exec_select_cancel`; this
        // is how an autocommit SELECT comes over the PostgreSQL wire
        self.gate_streamed_select(s)?;
        if !crate::expr_tree_has_subquery(s)
            && let Some(n) = self.try_exec_joined_streaming(s, cancel, &mut emit)?
        {
            return Ok(n);
        }
        // v7.39 (round 564) — an index-only range emits straight through. Below, the materialising
        // path builds a `Vec<Row>` and this function walks it once to borrow each cell back out; a
        // profile at 50k rows put a fifth of the connection thread's CPU on building and dropping
        // that vector alone.
        if let Some(n) = self.try_index_only_stream(s, &mut emit)? {
            return Ok(n);
        }
        self.arm_row_marks(s);
        let QueryResult::Rows { columns, rows } = self.exec_select_cancel(s, cancel)? else {
            return Err(EngineError::Unsupported(
                "streaming SELECT got a non-Rows result".into(),
            ));
        };
        let notices = self.row_notices(s, rows.len());
        crate::execute::emit_materialised(&columns, &rows, notices, cancel, &mut emit)
    }

    pub fn execute_readonly_select_streaming<F>(
        &self,
        sql: &str,
        cancel: CancelToken<'_>,
        emit: F,
    ) -> Result<usize, EngineError>
    where
        F: FnMut(crate::StreamItem<'_>) -> Result<(), EngineError>,
    {
        let r = self.execute_readonly_select_streaming_attempt(sql, cancel, emit);
        self.advisory_after_read_attempt(&r, true);
        r
    }

    fn execute_readonly_select_streaming_attempt<F>(
        &self,
        sql: &str,
        cancel: CancelToken<'_>,
        mut emit: F,
    ) -> Result<usize, EngineError>
    where
        F: FnMut(crate::StreamItem<'_>) -> Result<(), EngineError>,
    {
        cancel.check()?;
        self.install_statement_names();
        // one clock reading for this statement (`Engine::begin_statement`)
        let _stmt_clock = self.begin_statement();
        let (mut stmt, _) = self.parse_for_streaming(sql)?;
        // r1043 — the shared pre-pass. THIS is the route every autocommit SELECT takes over the
        // wire, and it was the copy that mattered: `WHERE b = decode(lpad(to_hex(7),16,'0'),'hex')`
        // came through here unfolded and cost 198 ms against 0.013 ms for the same statement's
        // `EXPLAIN ANALYZE` on the same connection, because EXPLAIN went through `prepare` and the
        // query did not.
        self.preprocess(&mut stmt);
        self.rewrite_for_run(&mut stmt);
        self.resolve_limit_exprs_in_statement(&mut stmt, cancel)?;
        let Statement::Select(s) = stmt else {
            return Err(EngineError::Unsupported(
                "execute_readonly_select_streaming: not a SELECT".into(),
            ));
        };
        // a joined projection of bound columns streams; any shape that
        // needs the whole result falls back to the materialising path
        self.gate_streamed_select(&s)?;
        if !crate::expr_tree_has_subquery(&s)
            && let Some(n) = self.try_exec_joined_streaming(&s, cancel, &mut emit)?
        {
            return Ok(n);
        }
        // Fall back: materialise then iterate. Mirrors the bottom
        // half of `exec_select_streaming` (execute.rs) but at the
        // read path — no `&mut self`, no `current_tx` flip.
        self.arm_row_marks(&s);
        let QueryResult::Rows { columns, rows } = self.exec_select_cancel(&s, cancel)? else {
            return Err(EngineError::Unsupported(
                "streaming SELECT got a non-Rows result".into(),
            ));
        };
        let notices = self.row_notices(&s, rows.len());
        crate::execute::emit_materialised(&columns, &rows, notices, cancel, &mut emit)
    }

    /// v4.5 — read path with cooperative cancellation. Token's
    /// `is_cancelled` is checked at the start (so a watchdog that
    /// already fired returns Cancelled immediately) and at row-loop
    /// checkpoints inside `exec_select`. SHOW paths are O(small) and
    /// don't bother checking.
    pub fn execute_readonly_with_cancel(
        &self,
        sql: &str,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        cancel.check()?;
        // one clock reading for this statement (`Engine::begin_statement`)
        let _stmt_clock = self.begin_statement();
        let (mut stmt, notices) = self.parse_leaving_collations(sql, true)?;
        self.refuse_duplicate_names(&stmt)?;
        // the same pre-pass `prepare` runs: every autocommit SELECT over
        // the wire comes through here
        self.preprocess(&mut stmt);
        self.rewrite_for_run(&mut stmt);
        let result = self.execute_readonly_stmt_with_cancel(stmt, cancel);
        if !notices.is_empty() {
            self.eval_notices.lock().splice(
                ..0,
                notices.into_iter().map(crate::eval_notices::parse_notice),
            );
        }
        result.map_err(|e| self.as_written(e, sql))
    }

    /// v7.18 — readonly dispatch on a pre-parsed `Statement`.
    /// Internal helper shared by the SQL-string path
    /// ([`Engine::execute_readonly_with_cancel`]) and the prepared-
    /// statement path ([`Engine::execute_readonly_prepared_on_snapshot_with_cancel`]).
    /// Statement-level transforms (clock rewrite, ORDER BY position,
    /// JOIN reorder, placeholder substitution) are the caller's
    /// responsibility — this helper assumes the AST is already
    /// execution-ready. Writes / DDL hit
    /// [`EngineError::WriteRequired`] the same way the SQL path does.
    fn execute_readonly_stmt_with_cancel(
        &self,
        stmt: Statement,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let r = self
            .execute_readonly_stmt_unsurfaced(stmt, cancel)
            .map_err(EngineError::surfacing_lock_wait);
        self.advisory_after_read_attempt(&r, false);
        r
    }

    fn execute_readonly_stmt_unsurfaced(
        &self,
        mut stmt: Statement,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        // v7.39 (read01 round 57) — the read path takes the SAME privilege gate
        // as `execute`. Skipping it here would have made every SELECT a way
        // around the ACL: the server dispatches read-only statements down this
        // path, not through `execute`.
        self.acl_check_statement(&stmt)?;
        self.install_statement_names();
        self.resolve_limit_exprs_in_statement(&mut stmt, cancel)?;
        let result = match stmt {
            Statement::Select(s) => self.exec_select_cancel(&s, cancel),
            Statement::ShowTables => Ok(self.exec_show_tables()),
            Statement::ShowDatabases => Ok(self.exec_show_databases()),
            Statement::ShowCreateTable(name) => self.exec_show_create_table(&name),
            Statement::ShowIndexes(name) => self.exec_show_indexes(&name),
            Statement::ShowStatus => Ok(self.exec_show_status()),
            Statement::ShowVariables => Ok(self.exec_show_variables()),
            Statement::ShowVariablesLike(p) => Ok(self.exec_show_variables_like(&p)),
            Statement::ShowProcesslist => Ok(self.exec_show_processlist()),
            Statement::ShowColumns(table) => self.exec_show_columns(&table),
            Statement::MysqlShow(s) => self.exec_mysql_show(&s),
            Statement::ShowUsers => Ok(self.exec_show_users()),
            // the wire routes `SHOW <name>` down the read path
            Statement::ShowParameter(name) => self.exec_show_parameter(name),
            Statement::ShowPublications => Ok(self.exec_show_publications()),
            Statement::ShowSubscriptions => Ok(self.exec_show_subscriptions()),
            Statement::WaitForWalPosition { .. } => Err(EngineError::Unsupported(
                "WAIT FOR WAL POSITION must be handled by the server layer".into(),
            )),
            Statement::Explain(e) if e.executed_dml().is_none() => self.exec_explain(&e, cancel),
            _ => Err(EngineError::WriteRequired),
        };
        self.enforce_row_limit(result)
    }
}
