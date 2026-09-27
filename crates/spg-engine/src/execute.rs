//! Statement execution + prepared-statement dispatch, split out of
//! `lib.rs` (lib.rs split 17). The public `execute` / `execute_in` /
//! `execute_with_cancel` entry points, the `prepare` / `prepare_cached`
//! / `describe_prepared` / `execute_prepared` prepared-statement path,
//! and the internal pipeline (`execute_inner_with_cancel` →
//! `execute_stmt_with_cancel`) that pre-resolves clock / sequence /
//! placeholder rewrites and routes each parsed Statement to its domain
//! handler (DDL / DML / SELECT / transaction / SHOW / …). Whole
//! `impl Engine` methods reached via the Engine type, so the public
//! surface is unchanged; `execute_stmt_with_cancel` is pub(crate) for
//! the plpgsql + trigger re-entry paths.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Statement;
use spg_sql::parser::{self, ParseError};
use spg_storage::{ColumnSchema, Value};

use crate::describe;
use crate::{
    CancelToken, Engine, EngineError, IMPLICIT_TX, QueryResult, TxId, expand_group_by_all,
    plan_cache, reorder, resolve_order_by_position, substitute_placeholders,
};

/// v7.38 Epic P — turn a caught panic payload into an
/// [`EngineError::Internal`]. Recovers a human-readable detail from the
/// common payload shapes (`&str` / `String`, and the injection framework's
/// typed `InjectedError`) so the wire layer sends a clean message; falls
/// back to a generic string when the payload type is opaque.
// r1051 — a stray `#[cfg(feature = "std")]` sat here (misattached
// between two doc comments) and gated this core/alloc-only function
// out of the no_std build while its two call sites stayed: no_std had
// not compiled since the GUC round, and nothing in the gate builds
// no_std, so nothing said so. The suite's first no_std probe did.
/// v7.38 (read01 P3.17) — reject a clearly-invalid value for a handful of
/// well-known typed GUCs (boolean / memory-size / duration), so a typo
/// like `SET work_mem = 'bogus'` errors like PG instead of silently
/// storing junk. Conservative: only GUCs whose type is unambiguous are
/// checked; every other name is accepted so pg_dump preambles and
/// unknown settings still load.
fn validate_known_guc(name: &str, value: &str) -> Result<(), EngineError> {
    let key = name.to_ascii_lowercase();
    let bad = || {
        EngineError::Unsupported(alloc::format!(
            "invalid value for parameter \"{name}\": \"{value}\""
        ))
    };
    let is_bool = matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "on" | "off" | "true" | "false" | "yes" | "no" | "1" | "0"
    );
    // Split a `<number><unit>` GUC value into its numeric head + unit tail.
    let split_unit = |s: &str| -> (String, String) {
        let st = s.trim();
        let cut = st
            .find(|c: char| c.is_ascii_alphabetic())
            .unwrap_or(st.len());
        (
            String::from(st[..cut].trim()),
            st[cut..].trim().to_ascii_lowercase(),
        )
    };
    let (num, unit) = split_unit(value);
    let is_size =
        num.parse::<f64>().is_ok() && matches!(unit.as_str(), "" | "b" | "kb" | "mb" | "gb" | "tb");
    let is_duration = num.parse::<i64>().is_ok()
        && matches!(unit.as_str(), "" | "us" | "ms" | "s" | "min" | "h" | "d");
    match key.as_str() {
        "enable_seqscan"
        | "enable_indexscan"
        | "enable_bitmapscan"
        | "enable_indexonlyscan"
        | "enable_hashjoin"
        | "enable_mergejoin"
        | "enable_nestloop"
        | "autovacuum"
        | "fsync"
        | "full_page_writes" => {
            if !is_bool {
                return Err(bad());
            }
        }
        "work_mem"
        | "maintenance_work_mem"
        | "shared_buffers"
        | "temp_buffers"
        | "effective_cache_size"
        | "wal_buffers" => {
            if !is_size {
                return Err(bad());
            }
        }
        "statement_timeout" | "lock_timeout" | "idle_in_transaction_session_timeout" => {
            if !is_duration {
                return Err(bad());
            }
        }
        // v7.39 (round 171) — synchronous_commit is a real, session-level
        // durability control now (the embedded execute path gates its
        // WAL-fsync wait on it); validate PG's value domain.
        "synchronous_commit" => {
            if !matches!(
                value.to_ascii_lowercase().as_str(),
                "on" | "off"
                    | "local"
                    | "remote_write"
                    | "remote_apply"
                    | "true"
                    | "false"
                    | "0"
                    | "1"
            ) {
                return Err(bad());
            }
        }
        // v7.39 (round 204) — enum GUCs reject an out-of-domain value
        // like PG (`SET client_min_messages = bogus` errors). PG's
        // message quotes the value with a trailing hint listing the
        // valid set; we match the leading, stable clause.
        "client_min_messages" => {
            if !matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "debug5"
                    | "debug4"
                    | "debug3"
                    | "debug2"
                    | "debug1"
                    | "log"
                    | "notice"
                    | "warning"
                    | "error"
                    | "fatal"
                    | "panic"
            ) {
                return Err(bad());
            }
        }
        // v7.39 (GUC knife 3) — the render GUCs reject invalid values
        // with PG's own texts (canonical-caps parameter names).
        "datestyle" => {
            if crate::session::parse_datestyle_parts(value, crate::eval::RenderStyle::default())
                .is_none()
            {
                return Err(EngineError::Unsupported(alloc::format!(
                    "invalid value for parameter \"DateStyle\": \"{value}\""
                )));
            }
        }
        "intervalstyle" => {
            if crate::session::parse_intervalstyle(value).is_none() {
                return Err(EngineError::Unsupported(alloc::format!(
                    "invalid value for parameter \"IntervalStyle\": \"{value}\""
                )));
            }
        }
        "extra_float_digits" => match value.trim().parse::<i64>() {
            Ok(n) if (-15..=3).contains(&n) => {}
            Ok(n) => {
                return Err(EngineError::Unsupported(alloc::format!(
                    "{n} is outside the valid range for parameter \
                         \"extra_float_digits\" (-15 .. 3)"
                )));
            }
            Err(_) => return Err(bad()),
        },
        _ => {}
    }
    Ok(())
}

fn panic_payload_to_engine_error(payload: &(dyn core::any::Any + Send)) -> EngineError {
    // The injection framework panics with a typed error; surface its
    // message so tests get a deterministic, informative string.
    #[cfg(feature = "injection-points")]
    if let Some(inj) = payload.downcast_ref::<crate::testkit::injection::InjectedError>() {
        return EngineError::Internal(alloc::format!("query aborted by internal error: {inj}"));
    }
    let detail = payload
        .downcast_ref::<&'static str>()
        .map(|s| String::from(*s))
        .or_else(|| payload.downcast_ref::<String>().cloned());
    match detail {
        Some(d) => EngineError::Internal(alloc::format!("query aborted by internal error: {d}")),
        None => EngineError::Internal(String::from("query aborted by internal error")),
    }
}

impl Engine {
    pub fn execute(&mut self, sql: &str) -> Result<QueryResult, EngineError> {
        self.execute_in_with_cancel(sql, IMPLICIT_TX, CancelToken::none())
    }

    /// v7.38 (read01 P3.20) — handle a bare `SELECT set_config(name, value,
    /// is_local)` by writing the GUC to the same session store `SET` uses
    /// (honouring `is_local` via the transaction undo log), so set_config,
    /// SHOW, current_setting, and pg_settings all agree. Returns `None`
    /// (fall through to the ordinary read-only path) unless the statement is
    /// exactly that shape — set_config buried in a FROM/WHERE/CTE, or over a
    /// non-text name, keeps the old value-returning behaviour.
    fn try_exec_set_config(
        &mut self,
        s: &spg_sql::ast::SelectStatement,
    ) -> Result<Option<QueryResult>, EngineError> {
        use spg_sql::ast::{Expr, SelectItem};
        if s.from.is_some() || s.where_.is_some() || !s.ctes.is_empty() || s.items.len() != 1 {
            return Ok(None);
        }
        let SelectItem::Expr { expr, .. } = &s.items[0] else {
            return Ok(None);
        };
        let Expr::FunctionCall { name, args, .. } = expr else {
            return Ok(None);
        };
        if !(name.eq_ignore_ascii_case("set_config")
            || name.eq_ignore_ascii_case("pg_catalog.set_config"))
            || !(args.len() == 2 || args.len() == 3)
        {
            return Ok(None);
        }
        // Evaluate the arguments against an empty row.
        let empty: Vec<ColumnSchema> = Vec::new();
        let (name_v, value_v, local_v);
        {
            let ctx = self.ev_ctx(&empty, None);
            let dummy = spg_storage::Row::new(Vec::new());
            name_v = crate::eval::eval_expr(&args[0], &dummy, &ctx).map_err(EngineError::Eval)?;
            value_v = crate::eval::eval_expr(&args[1], &dummy, &ctx).map_err(EngineError::Eval)?;
            local_v = if args.len() == 3 {
                crate::eval::eval_expr(&args[2], &dummy, &ctx).map_err(EngineError::Eval)?
            } else {
                Value::Bool(false)
            };
        }
        let single = |v: Value<'static>| QueryResult::Rows {
            columns: alloc::vec![ColumnSchema::new(
                "set_config",
                spg_storage::DataType::Text,
                true
            )],
            rows: alloc::vec![spg_storage::Row::new(alloc::vec![v])],
        };
        let pname = match name_v {
            Value::Text(s) => s.into_owned(),
            // set_config(NULL, …) is a no-op returning NULL (PG).
            Value::Null => return Ok(Some(single(Value::Null))),
            _ => return Ok(None),
        };
        let is_local = matches!(local_v, Value::Bool(true));
        // A NULL value resets the GUC to its default (PG), returning NULL.
        let pval = match value_v {
            Value::Text(s) => s.into_owned(),
            Value::Null => {
                self.clear_param_in_session(&pname);
                return Ok(Some(single(Value::Null)));
            }
            _ => return Ok(None),
        };
        // v7.39 — `set_config` IS `SET` in function form, so it refuses
        // what `SET` refuses. It used to hand back the value it was
        // given for any name at all, so `set_config('nosuch_guc', 'x',
        // false)` answered `x` where PG errors — a typo'd parameter
        // reported as applied.
        if let Some(msg) = self.reject_unsettable_guc(&pname) {
            return Err(EngineError::Unsupported(msg));
        }
        validate_known_guc(&pname, &pval)?;
        if is_local {
            self.set_local_param(pname, spg_sql::ast::SetValue::String(pval.clone()));
        } else {
            self.set_param_in_session(pname, spg_sql::ast::SetValue::String(pval.clone()));
        }
        Ok(Some(single(Value::text(pval))))
    }

    /// v4.5 — write path with cooperative cancellation. Same dispatch
    /// as `execute_in_with_cancel(sql, IMPLICIT_TX, cancel)`. Kept as
    /// a separate entry point for backward-compat with the v4.5
    /// public API.
    pub fn execute_with_cancel(
        &mut self,
        sql: &str,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        self.execute_in_with_cancel(sql, IMPLICIT_TX, cancel)
    }

    /// v4.41.1 multi-slot write entry. Routes `sql` through the TX
    /// slot identified by `tx_id` so spg-server dispatch can scope
    /// each implicit-wrap BEGIN..stmt..COMMIT to its own slot in
    /// `tx_catalogs`. `IMPLICIT_TX` is the legacy single-slot path
    /// every other caller (engine self-tests, replay, spg-embedded)
    /// implicitly takes via `execute()` / `execute_with_cancel()`.
    pub fn execute_in(&mut self, sql: &str, tx_id: TxId) -> Result<QueryResult, EngineError> {
        self.execute_in_with_cancel(sql, tx_id, CancelToken::none())
    }

    /// v4.41.1 write path with cooperative cancellation + explicit TX
    /// scope. Sets `self.current_tx` for the duration of the call so
    /// every `exec_*` helper transparently sees its TX's shadow
    /// catalog and savepoint stack; restores on exit so the field is
    /// only valid mid-call (no leakage across calls).
    pub fn execute_in_with_cancel(
        &mut self,
        sql: &str,
        tx_id: TxId,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        // v7.38 P0 元机制 A — establish the per-engine injection
        // scope for the duration of this execute. The guard pops
        // the store on drop so nested or sibling engines don't see
        // ours. No-op in release builds (feature off).
        let _inj = self.enter_injection_scope();
        // v7.39 (read01 round 46) — NOTICEs are per-statement: clear the
        // buffer here so one statement's "…, skipping" can never leak into
        // the next one's NoticeResponse batch.
        self.sess_mut().pending_notices.clear();
        let saved = self.current_tx;
        self.current_tx = Some(tx_id);
        // v7.40.12 — an undrained `pg_sleep` request must not leak into
        // the next statement.
        self.pending_sleep_us = 0;
        // v7.37.15 (Epic W slice 2) — memoized autocommit writer version
        // is scoped to one statement. Save + reset like `current_tx` so
        // a re-entrant execute (e.g. deferred trigger SQL) can't leak its
        // version into ours, and ours never leaks to the next statement.
        let saved_stmt_wv = self.stmt_writer_version;
        self.stmt_writer_version = None;
        self.rel_lock_waiting
            .store(false, core::sync::atomic::Ordering::Relaxed);
        // 9.0.0 — and the statement's own clock reading, taken before
        // anything it contains is folded. A re-entrant execute (a
        // trigger's SQL) inherits the reading of the statement that
        // provoked it.
        let _stmt_clock = self.begin_statement();
        // v7.34 (crash-recovery P0 #2) — row-level redo capture. Arm the
        // active catalog before dispatch; on success drain the physical
        // changes into `last_redo` for the embedding layer's WAL, on
        // failure discard them (a failed statement leaves no redo; the
        // drain clears the tables' capture buffers either way).
        // v7.39 (round 736, S14/B3) — a delta-maintainable materialized
        // view needs the same physical change stream the WAL reads, so
        // its presence enables capture too (the fan-out below copies;
        // `last_redo` stays the embedding layer's alone).
        let matview_capture = !self.world.matview_maintainable.is_empty();
        // 9.2.0 — a statement outside a transaction that shares the
        // committed database only reads it: it has no rows to capture, and
        // the switch is the committed catalog's.
        let reads_the_base = self.world.is_shared() && !self.tx_catalogs.contains_key(&tx_id);
        let captures = (self.redo_capture || matview_capture) && !reads_the_base;
        if captures {
            self.active_catalog_mut().enable_redo_all();
        } else if reads_the_base {
        } else if self.active_catalog().any_redo_capturing() {
            // 9.1.0 — `drain_redo` now leaves capture on (so the sweep
            // writes only the tables that captured something), which
            // makes turning it OFF this statement's job when capture is
            // no longer wanted.
            //
            // Asked through the READ-ONLY catalog first, and only then
            // taken for writing. `active_catalog_mut` marks a
            // transaction's shadow dirty, and the first cut called it on
            // every statement: a read-only REPEATABLE READ transaction
            // then looked as though it had written, and its COMMIT
            // installed the catalog it froze at BEGIN — erasing whatever
            // other connections had committed meanwhile.
            // `round559_a_frozen_view_keeps_its_count` and
            // `a_readonly_repeatable_read_commit_does_not_revert_another_connection`
            // caught it.
            self.active_catalog_mut().disable_redo_all();
        }
        // v7.38 Epic P (panic isolation) — run statement execution
        // behind a catch_unwind firewall so a panic in query
        // processing surfaces as an ordinary `EngineError` (after
        // rolling the in-flight tx back) instead of unwinding through
        // the server's engine `RwLock` write guard (which would poison
        // it) or aborting the process. NO-OP under the release
        // `panic = "abort"` profile — the process aborts before any
        // unwind reaches here; active in dev/test (`panic = "unwind"`)
        // and once a later slice flips the release profile.
        // 9.2.0 — THIS statement's slot. `in_transaction()` asks whether
        // any connection has one open, and under a steady transactional
        // load one always has: no autocommit statement was counted.
        let pre_in_tx = self.tx_catalogs.contains_key(&tx_id);
        // v7.40.11 — the OK packet's insert id describes THIS statement,
        // so it is cleared before the statement rather than after: an
        // UPDATE that follows an INSERT must report no key, and a JDBC
        // caller turns whatever is here into `getGeneratedKeys()`.
        self.statement_insert_id
            .store(0, core::sync::atomic::Ordering::Relaxed);
        let result = self.execute_inner_catching(sql, cancel);
        // v7.39 (round 426) — MySQL's ROW_COUNT() reads what the LAST
        // statement did. Measured on MariaDB 11: a DML statement leaves the
        // number of rows it changed (0 when it matched none), a
        // row-returning statement leaves -1, and DDL leaves 0. One place,
        // because every statement funnels through here — and it must be
        // AFTER the dispatch, so ROW_COUNT()'s own SELECT is what sets -1
        // for the call after it (as MariaDB does).
        //
        // A failed statement leaves the previous value alone: MariaDB keeps
        // the last successful statement's count through an error.
        if let Ok(res) = &result {
            self.sess_mut().row_count = match res {
                QueryResult::CommandOk { affected, .. } => i64::try_from(*affected).unwrap_or(-1),
                QueryResult::Rows { .. } => -1,
            };
        }
        // v7.39 (pg_stat knife A) — PG counts every statement outside a
        // transaction block as one implicit xact (commit on success,
        // rollback on error). Statements INSIDE a block are counted
        // once, by exec_commit / exec_rollback; BEGIN itself (state
        // flips outside -> inside) and the block-closers (inside ->
        // outside, counted in their exec fns) are skipped here.
        if !pre_in_tx && !self.tx_catalogs.contains_key(&tx_id) {
            let ctr = if result.is_ok() {
                &self.shared.xact_commit
            } else {
                &self.shared.xact_rollback
            };
            ctr.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        }
        // r196 — a statement that did NOT run inside its own open tx
        // slot (autocommit, or a COMMIT/ROLLBACK that just closed its
        // slot) may have moved the committed base; bump the epoch so
        // OTHER open txs know their next RC rebase is real. The test
        // must be per-statement (`tx_catalogs` membership of THIS
        // call's tx_id), not the global `in_transaction()` — a
        // concurrent autocommit while some tx is open is exactly the
        // case the rebase exists for (the first cut used the global
        // check and 10 isolation pins caught the missed bumps).
        // Deliberately over-approximate (reads bump too — an extra
        // rebase is only slower, never wrong).
        if !self.tx_catalogs.contains_key(&tx_id) {
            // In a read section the statement moved nothing.
            if !self.world.is_shared() {
                self.world.commit_epoch = self.world.commit_epoch.wrapping_add(1);
            }
            // v7.39 (round 306) — large-object descriptors live only as
            // long as the transaction that opened them, so this is
            // exactly where they die: an autocommit statement (the
            // implicit transaction just ended) or the COMMIT / ROLLBACK
            // that closed the slot. Numbering restarts from 0, as PG's
            // does. Same per-slot witness as the epoch bump above —
            // another connection's open transaction must not keep this
            // one's descriptors alive.
            self.sess_mut().lo_descriptors.clear();
            self.sess_mut().lo_next_fd = 0;
        }
        if captures {
            let mut drained = self.active_catalog_mut().drain_redo();
            if result.is_ok() {
                if matview_capture {
                    self.fan_out_matview_deltas(&drained);
                }
                // v7.37.15 (Epic W slice 2) — stamp the real committing
                // writer version onto every change this statement
                // produced. All changes from one statement share the one
                // version (the statement's xmin/xmax): in autocommit it's
                // the memoized value the writes already used; inside an
                // explicit tx it's the deterministic tx entry. Purely
                // additive metadata — replay still resolves by physical
                // position and ignores `writer_version` (later slice).
                if !drained.is_empty() {
                    let v = self.writer_version_for_current_stmt();
                    for change in &mut drained {
                        change.set_writer_version(v);
                    }
                }
                if self.redo_capture {
                    self.last_redo = drained;
                }
            }
        }
        self.current_tx = saved;
        self.stmt_writer_version = saved_stmt_wv;
        result
    }

    /// v6.1.1 — parse and pre-process a SQL string ONCE so the
    /// resulting [`Statement`] can be cached and re-executed via
    /// [`Engine::execute_prepared`]. Returns the same `Statement`
    /// the simple-query path would synthesise internally (clock
    /// rewrites + ORDER BY position-ref resolution applied at
    /// prepare time, since both are session-independent). The
    /// `$N` placeholders in the SQL stay as `Expr::Placeholder(n)`
    /// nodes; they're resolved to concrete values per-call by
    /// `execute_prepared`'s substitution walk.
    ///
    /// Pgwire's `Parse` (P) message lands here.
    /// 9.2.0 — the clock calls stay: a prepared statement reads the clock
    /// when it runs, as PostgreSQL's does. Folded here, an extended-protocol
    /// statement answered `now()` with the moment it was PARSED, not the
    /// start of the transaction it ran in.
    pub fn prepare(&self, sql: &str) -> Result<Statement, ParseError> {
        let mut stmt = parser::parse_statement_with(sql, self.sql_dialect())?;
        self.preprocess_rest(&mut stmt);
        Ok(stmt)
    }

    /// 9.2.0 — whether the statement just run was a COMMIT that its
    /// aborted transaction turned into a ROLLBACK. A host that logs
    /// statements must log it as ROLLBACK: the statement that failed was
    /// never logged, so a replay of `COMMIT` would commit the transaction
    /// the live server rolled back (measured: 0 rows live, 1 after a
    /// restart).
    #[must_use]
    pub const fn statement_ran_as_rollback(&self) -> bool {
        self.ran_as_rollback
    }

    /// 9.0.0 — begin a statement: read the clock once, here, and hand
    /// back the guard that releases the reading. Every clock function
    /// the statement folds — including the ones inside a view's body,
    /// which is parsed during execution — answers from it.
    ///
    /// Beginning a statement inside one is a no-op, so an entry point
    /// may open it without asking whether its caller already did.
    /// The wire layers open it per protocol message; the engine's own
    /// entry points open it for callers that embed the engine.
    pub fn begin_statement(&self) -> crate::clock::StatementClock {
        crate::clock::StatementClock::begin(self.clock)
    }

    /// 9.2.0 — begin a statement whose clock reading is `micros` (the
    /// statements of one simple-query message share the moment it
    /// arrived, as PostgreSQL's `statement_timestamp()` does), drawing on
    /// the session's random state as it stands.
    pub fn begin_statement_at(&self, micros: i64) -> crate::clock::StatementClock {
        crate::clock::StatementClock::begin_at(crate::StatementInputs {
            at: micros,
            random: crate::eval::math::random_state(),
            uuid_floor: crate::clock::current_uuid_floor(),
        })
    }

    /// The floor a statement has to cross to reach the slow-query log,
    /// or `None` when nothing is logged.
    ///
    /// 9.0.4 — the SESSION's `log_min_duration_statement` first. It was
    /// read from the environment at boot and nowhere else, so the
    /// documented way to turn slow-query logging on —
    ///
    ///   SET log_min_duration_statement = 1;
    ///
    /// — was accepted, was reflected by `SHOW`, and logged nothing.
    /// Measured against PostgreSQL 18.6, which logs the next statement.
    /// PG's scale: milliseconds, `-1` off, `0` everything.
    #[must_use]
    pub fn slow_query_threshold_us(&self) -> Option<u64> {
        match self.session_param("log_min_duration_statement") {
            Some(v) => match v.trim().trim_end_matches("ms").parse::<i64>() {
                Ok(ms) => u64::try_from(ms).ok().map(|ms| ms.saturating_mul(1_000)),
                // Unparseable is not a reason to change what the server
                // was started with.
                Err(_) => self.slow_query_threshold_us,
            },
            None => self.slow_query_threshold_us,
        }
    }

    /// 9.0.4 — the instant a runtime DEFAULT answers the clock with.
    ///
    /// PostgreSQL reads the clock once per transaction, and `now()` in a
    /// DEFAULT answers from that reading exactly as `now()` in the
    /// statement's own text does — so every row of one INSERT carries the
    /// same timestamp. See [`crate::ddl::eval_runtime_default_free`].
    pub(crate) fn default_now_micros(&self) -> Option<i64> {
        // Readings already taken, in the order `clock_at` prefers them.
        // Not `clock_at()` itself: it reads the wall clock for a field
        // this does not use, and a host whose clock counts its calls
        // (the slow-query log's test clock) can tell.
        self.current_tx
            .and_then(|tx| self.tx_catalogs.get(&tx))
            .and_then(|st| st.xact_start_micros)
            .or_else(crate::clock::stmt_start_micros)
            .or_else(|| self.clock.map(|f| f()))
    }

    /// 9.0.4 — the instant and the random state the running statement
    /// started from, for a host that records them.
    ///
    /// `None` when no statement is running, or when no clock is
    /// installed — there is nothing to record then.
    #[must_use]
    pub fn statement_volatiles(&self) -> Option<crate::StatementInputs> {
        crate::statement_volatiles()
    }

    /// 9.0.4 — run `sql` the way recovery has to: at the instant it
    /// first ran, drawing from the random state it first drew from.
    ///
    /// SPG's WAL records the SQL TEXT, so recovery RUNS the statement
    /// again. Every value it derived from the clock or the PRNG was
    /// therefore derived afresh: on the published 9.0.3, a
    /// `DEFAULT now()` column came back holding the moment of
    /// recovery, one restart after another, and stopped moving only
    /// once a CHECKPOINT had written the row out. PostgreSQL 18.6
    /// keeps what it stored. Handing the statement back its own
    /// readings is what makes running it again produce what it
    /// produced.
    ///
    /// # Errors
    /// Whatever the statement raises.
    pub fn replay_statement(
        &mut self,
        inputs: crate::StatementInputs,
        sql: &str,
    ) -> Result<QueryResult, EngineError> {
        self.replay_with_inputs(inputs, |e| e.execute(sql))
    }

    /// Run `run` with the clock answering `at_micros` and the PRNG in
    /// `random_state`, as the statement being replayed first ran.
    pub(crate) fn replay_with_inputs(
        &mut self,
        inputs: crate::StatementInputs,
        run: impl FnOnce(&mut Self) -> Result<QueryResult, EngineError>,
    ) -> Result<QueryResult, EngineError> {
        let at_micros = inputs.at;
        let saved_clock = self.clock;
        let saved_fixed = crate::FIXED_CLOCK_MICROS.load(core::sync::atomic::Ordering::Relaxed);
        crate::FIXED_CLOCK_MICROS.store(at_micros, core::sync::atomic::Ordering::Relaxed);
        // `clock_timestamp()` reads the clock itself rather than the
        // statement's pinned start, so the clock has to answer the
        // recorded instant too, not just the statement guard.
        self.clock = Some(crate::fixed_clock_from_env);
        let out = {
            let _stmt = crate::clock::StatementClock::begin_at(inputs);
            run(self)
        };
        self.clock = saved_clock;
        crate::FIXED_CLOCK_MICROS.store(saved_fixed, core::sync::atomic::Ordering::Relaxed);
        out
    }

    /// 8.0.3 — the three clock readings for the statement being prepared:
    /// the transaction's BEGIN when this slot has one open, the statement's
    /// own start otherwise, and the wall clock. See `clock::ClockAt`.
    pub(crate) fn clock_at(&self) -> Option<crate::clock::ClockAt> {
        let clock = self.clock?;
        // 9.0.0 — the statement's start is read once, when it starts, so
        // everything it grows on the way — a view's body above all —
        // folds to the same instant. See `clock::StatementClock`.
        let stmt = crate::clock::stmt_start_micros().unwrap_or_else(clock);
        let xact = self
            .current_tx
            .and_then(|tx| self.tx_catalogs.get(&tx))
            .and_then(|st| st.xact_start_micros)
            .unwrap_or(stmt);
        Some(crate::clock::ClockAt {
            xact,
            stmt,
            wall: crate::clock::WallClock::Read(clock),
        })
    }

    /// r1043 — every pre-pass a parsed statement gets before execution,
    /// in one place.
    ///
    /// There were two copies. `prepare` had clock rewrites, `GROUP BY
    /// ALL` expansion, ORDER BY position resolution and the JOIN reorder;
    /// `execute_readonly_with_cancel` — the path EVERY autocommit SELECT
    /// takes over the wire — had the same list minus the `GROUP BY ALL`
    /// expansion, and then r1042 added constant folding to one of them.
    ///
    /// The result was a plan that `EXPLAIN` described and the wire did not
    /// run: `WHERE b = decode(lpad(to_hex(7),16,'0'),'hex')` planned as an
    /// index scan and took 194 ms, against 0.009 ms for the same statement
    /// through the embedded API, on the same build and the same 400,000
    /// rows. EXPLAIN went through `prepare`; the query did not.
    ///
    /// One function, both callers. A pass added here reaches every route
    /// by construction rather than by remembering.
    ///
    /// Returns whether it folded a clock call — a statement that did
    /// now holds an instant, which is why the plan cache may not keep
    /// it (see `PreparedPlan::needs_preprocess`).
    pub(crate) fn preprocess(&self, stmt: &mut Statement) -> bool {
        let clock_folded = self.fold_clock_calls(stmt);
        self.preprocess_rest(stmt);
        clock_folded
    }

    /// 9.2.0 — replace `now()` and its family with this statement's
    /// readings (the transaction's start, the statement's, the wall
    /// clock); whether any was there.
    pub(crate) fn fold_clock_calls(&self, stmt: &mut Statement) -> bool {
        let Some(at) = self.clock_at() else {
            return false;
        };
        crate::clock::rewrite_clock_calls_at(
            stmt,
            at,
            self.sess().speaks_mysql,
            self.session_tz_offset_at(at.xact),
        )
    }

    /// 9.2.0 — every pre-pass but the clock's: what a statement prepared
    /// now and run later gets now. Its clock is read when it runs
    /// (`execute_stmt_with_cancel`), in the transaction it runs in.
    pub(crate) fn preprocess_rest(&self, stmt: &mut Statement) {
        // r1042 — evaluate the constant parts of every predicate once,
        // here, instead of once per row. A cast on a literal is the
        // common case and it was costing an index seek: `WHERE id = 7`
        // sought and `WHERE id = 7::int` scanned, 23x apart at 400k rows.
        crate::constfold::fold_statement(stmt);
        if let Statement::Select(s) = stmt {
            // v6.4.1 — expand `GROUP BY ALL` to every non-aggregate
            // SELECT-list item BEFORE position / alias resolution so
            // downstream passes see the explicit list.
            expand_group_by_all(s);
            resolve_order_by_position(s);
            // v6.2.3 — cost-based JOIN reorder. No-op for
            // single-table FROMs or any non-INNER join shape.
            // v7.38 元机制 D — `SPG_TEST_PLAN_DETERMINISTIC=1` gates
            // this so regression tests pin a stable join order.
            reorder::reorder_joins_with(
                s,
                &self.world.catalog,
                &self.world.statistics,
                self.env_cfg.plan_deterministic,
            );
        }
    }

    /// v6.3.0 — cached prepare. Returns a cloned `Statement` from
    /// the plan cache on hit, runs the full `prepare()` path on miss
    /// and inserts the resulting plan before returning. Skipping the
    /// parse + JOIN-reorder pipeline on hit is the dominant win for
    /// JDBC / sqlx / pgx clients that reuse the same SQL string.
    ///
    /// Returns a cloned `Statement` (not a borrow) because the
    /// pgwire layer owns its `PreparedStmt` map per-session and the
    /// engine-level cache must stay available for other sessions.
    /// Clone cost on a 5-table JOIN AST is well under the parse cost
    /// it replaces.
    /// v7.39 (round 192) — bump the engine-side per-table DML
    /// counters (pg_stat_user_tables n_tup_*). Non-transactional by
    /// design, like PG's stats collector.
    pub(crate) fn note_table_write(&mut self, table: &str, ins: u64, upd: u64, del: u64) {
        let mut writes = self.shared.table_write_stats.lock();
        let e = writes
            .entry(alloc::string::String::from(table))
            .or_insert((0, 0, 0));
        e.0 = e.0.saturating_add(ins);
        e.1 = e.1.saturating_add(upd);
        e.2 = e.2.saturating_add(del);
        // 9.0.5 — the two "since" counters autovacuum and autoanalyze
        // are judged on, which PostgreSQL 18 reports beside them.
        let mut maintenance = self.shared.table_maintenance_stats.lock();
        let m = maintenance
            .entry(alloc::string::String::from(table))
            .or_default();
        m.mod_since_analyze = m
            .mod_since_analyze
            .saturating_add(ins)
            .saturating_add(upd)
            .saturating_add(del);
        m.ins_since_vacuum = m.ins_since_vacuum.saturating_add(ins);
    }

    /// 9.0.5 — one VACUUM over `table` finished. `auto` separates the
    /// daemon's from an operator's, which PostgreSQL counts apart.
    pub(crate) fn note_vacuum(&mut self, table: &str, at_us: i64, took_us: u64, auto: bool) {
        let mut maintenance = self.shared.table_maintenance_stats.lock();
        let m = maintenance
            .entry(alloc::string::String::from(table))
            .or_default();
        m.ins_since_vacuum = 0;
        if auto {
            m.autovacuum_count = m.autovacuum_count.saturating_add(1);
            m.total_autovacuum_us = m.total_autovacuum_us.saturating_add(took_us);
        } else {
            m.vacuum_count = m.vacuum_count.saturating_add(1);
            m.total_vacuum_us = m.total_vacuum_us.saturating_add(took_us);
            m.last_vacuum_us = Some(at_us);
        }
    }

    /// 9.0.5 — one ANALYZE over `table` finished.
    pub(crate) fn note_analyze(&mut self, table: &str, took_us: u64, auto: bool) {
        let mut maintenance = self.shared.table_maintenance_stats.lock();
        let m = maintenance
            .entry(alloc::string::String::from(table))
            .or_default();
        m.mod_since_analyze = 0;
        if auto {
            m.autoanalyze_count = m.autoanalyze_count.saturating_add(1);
            m.total_autoanalyze_us = m.total_autoanalyze_us.saturating_add(took_us);
        } else {
            m.analyze_count = m.analyze_count.saturating_add(1);
            m.total_analyze_us = m.total_analyze_us.saturating_add(took_us);
        }
    }

    pub fn prepare_cached(&mut self, sql: &str) -> Result<Statement, ParseError> {
        // v7.39 (round 200) — don't cache LARGE statements. A 24 KB
        // multi-row VALUES INSERT paid a full AST deep-clone (~640 µs)
        // just to enter the plan cache, where a unique bulk statement
        // is never reused — and at that size a cache hit would only
        // save the ~190 µs re-parse anyway. The threshold keeps every
        // ORM-shaped statement (small, repeated) on the cached path.
        const PLAN_CACHE_MAX_SQL_BYTES: usize = 4096;
        if sql.len() > PLAN_CACHE_MAX_SQL_BYTES {
            return self.prepare(sql);
        }
        // 9.2.0 — plans another connection's DDL made stale.
        let epoch = self
            .shared
            .plan_epoch
            .load(core::sync::atomic::Ordering::Relaxed);
        if self.sess().plan_epoch_seen != epoch {
            let bag = self.sess_mut();
            bag.plan_cache.clear();
            bag.plan_epoch_seen = epoch;
        }
        // v6.3.1 — version-aware lookup. If the cached plan was
        // prepared before the most recent ANALYZE, evict and replan.
        let current_version = self.world.statistics.version();
        // 9.0.0 — a hit on a clock-bearing statement hands back the
        // PARSE and runs the pre-passes here, so the fold reads this
        // execution's clock. See `PreparedPlan::needs_preprocess`.
        let hit = self
            .sess_mut()
            .plan_cache
            .get(sql)
            .filter(|plan| plan.statistics_version == current_version)
            .map(|plan| (plan.stmt.clone(), plan.needs_preprocess));
        if let Some((mut stmt, needs_preprocess)) = hit {
            if needs_preprocess {
                self.preprocess_rest(&mut stmt);
            }
            return Ok(stmt);
        }
        // Stale entry (prepared before the most recent ANALYZE), or no
        // entry — either way, replan.
        self.sess_mut().plan_cache.evict(sql);
        let parsed = parser::parse_statement_with(sql, self.sql_dialect())?;
        let mut stmt = parsed.clone();
        // 9.2.0 — unfolded (see `prepare`); whether it reads the clock
        // still decides what the cache keeps.
        let clock_folded = crate::clock::statement_reads_the_clock(&stmt, self.sess().speaks_mysql);
        self.preprocess_rest(&mut stmt);
        let source_tables = plan_cache::collect_source_tables(&stmt);
        let plan = plan_cache::PreparedPlan {
            stmt: if clock_folded { parsed } else { stmt.clone() },
            statistics_version: current_version,
            source_tables,
            describe_columns: alloc::vec::Vec::new(),
            needs_preprocess: clock_folded,
        };
        self.sess_mut().plan_cache.insert(String::from(sql), plan);
        Ok(stmt)
    }

    /// v6.3.0 — read-only accessor for tests and v6.3.1 invalidation.
    pub fn plan_cache(&self) -> &plan_cache::PlanCache {
        &self.sess().plan_cache
    }

    /// v7.38 (mailrs prod 7.35 pool-exhaustion incident) — boot-time
    /// plan-IR cache warm-up. Walks `sqls`, calls `prepare_cached`
    /// on each one. Each successful prepare leaves the parsed +
    /// reordered + clock-rewritten `Statement` in the engine-wide
    /// plan cache; subsequent `Engine::execute` / `execute_prepared`
    /// for the same SQL skips parse + JOIN reorder. Returns the
    /// count of successfully cached statements.
    ///
    /// The mailrs `Database::new` boot path is the expected caller:
    /// pre-warm the top-N query shapes (inbox listing, contacts
    /// search, stats) so the first user-facing request doesn't
    /// pay the 2-3 s first-fire cost on the readonly-blocking
    /// sqlx pool — which (under prod concurrency) exhausts the
    /// pool and stalls the whole UI.
    pub fn warm_up_plan_cache(&mut self, sqls: &[&str]) -> usize {
        let mut warmed = 0;
        for sql in sqls {
            if self.prepare_cached(sql).is_ok() {
                warmed += 1;
            }
        }
        warmed
    }

    /// v7.38 (mailrs prod 7.35 pool-exhaustion incident) — boot-time
    /// cold-tier OS page-cache warm-up. Walks every table in the
    /// active catalog, iterates the cold rows via the existing
    /// BTree-driven `iter_cold_rows_of_table`, drops the rows on
    /// the floor. The walk's side effect is that every cold
    /// segment file gets mmap-read once — the OS page cache then
    /// serves subsequent queries without disk I/O.
    ///
    /// Returns the total cold rows touched across all tables.
    /// On a hot-only catalog (no `cold_segments` populated) the
    /// call is a near-no-op.
    pub fn warm_up_cold_tier(&self) -> usize {
        let catalog = self.active_catalog();
        let mut total = 0;
        for name in catalog.table_names() {
            if let Some(table) = catalog.get(&name) {
                let rows = self.iter_cold_rows_of_table(table);
                total += rows.len();
            }
        }
        total
    }

    /// v6.3.0 — mutable accessor for v6.3.1 invalidation hooks.
    pub fn plan_cache_mut(&mut self) -> &mut plan_cache::PlanCache {
        &mut self.sess_mut().plan_cache
    }

    /// v6.3.3 — Describe a prepared `Statement` without executing.
    /// Returns `(parameter_oids, output_columns)`. Empty
    /// `output_columns` means the statement has no row-producing shape
    /// we could resolve here — the pgwire layer maps that to `NoData`.
    ///
    /// v7.39 (round 462) — a SELECT over a system catalog view resolves
    /// against the same materialised catalog execution builds, so the
    /// two paths cannot disagree about what a system view looks like.
    /// v7.40.11 — Describe, but refusing a statement that cannot run.
    ///
    /// `describe_prepared` answers a SHAPE and has no way to say "this
    /// statement is not valid", so it answered one for statements
    /// PostgreSQL refuses at Parse:
    ///
    /// ```text
    ///                                  PG 18.6                     SPG
    ///   SELECT * FROM no_such_table    relation … does not exist    no columns
    ///   SELECT nosuchcol FROM pg_class column … does not exist      nosuchcol|text
    /// ```
    ///
    /// The second is the worse one: it invents a column and gives it a
    /// type. A driver that prepares such a statement is told it
    /// succeeded and fails at Execute, one round trip later, and a tool
    /// that only ever Describes — a schema browser, a query builder —
    /// is told a lie it never gets corrected on.
    ///
    /// The checks are the ones the read path already runs before it
    /// executes anything; this is the same pair, one step earlier, so
    /// Describe and Execute cannot disagree about whether a statement
    /// is valid.
    ///
    /// # Errors
    /// Whatever the validation says: an unknown relation, an unknown
    /// column, a function called with the wrong arity.
    pub fn describe_prepared_checked(
        &self,
        stmt: &Statement,
    ) -> Result<(Vec<u32>, Vec<ColumnSchema>), EngineError> {
        if let Statement::Select(s) = stmt {
            // The catalog `describe_prepared` will answer against, chosen
            // the same way, so the check and the shape are taken from one
            // view of the world. A system view the engine cannot
            // materialise fails here with the message the read path gives
            // it.
            let staged = if crate::system_catalog::select_references_meta_view(s) {
                Some(self.meta_view_catalog(s)?)
            } else {
                None
            };
            let cat = staged.as_ref().unwrap_or_else(|| self.active_catalog());
            self.validate_from_relations(s, cat)?;
            self.validate_clause_columns_in(s, cat)?;
            self.validate_function_names(s)?;
            self.validate_literal_coercions(s)?;
            self.validate_function_arity(s)?;
            self.validate_cast_targets(s)?;
            self.validate_predicate_is_boolean(s)?;
            self.validate_subquery_qualified_columns(s)?;
        } else {
            self.validate_dml(stmt, self.active_catalog())?;
        }
        Ok(self.describe_prepared(stmt))
    }

    fn describe_dialect(&self) -> describe::Dialect {
        describe::Dialect::of_engine(self.sess().speaks_mysql)
    }

    /// 9.2.0 — [`Self::describe_prepared`]'s columns, without inferring
    /// the parameter types (a portal's are settled by its Bind).
    #[must_use]
    pub fn describe_columns(&self, stmt: &Statement) -> Vec<ColumnSchema> {
        if let Statement::Select(s) = stmt {
            if crate::system_catalog::select_references_meta_view(s)
                && let Ok(catalog) = self.meta_view_catalog(s)
            {
                return describe::describe_columns_in(stmt, &catalog, self.describe_dialect());
            }
        }
        describe::describe_columns_in(stmt, self.active_catalog(), self.describe_dialect())
    }

    pub fn describe_prepared(&self, stmt: &Statement) -> (Vec<u32>, Vec<ColumnSchema>) {
        if let Statement::Select(s) = stmt {
            if crate::system_catalog::select_references_meta_view(s)
                && let Ok(catalog) = self.meta_view_catalog(s)
            {
                return describe::describe_prepared_in(stmt, &catalog, self.describe_dialect());
            }
        }
        describe::describe_prepared_in(stmt, self.active_catalog(), self.describe_dialect())
    }

    /// v6.1.1 — execute a [`Statement`] previously returned by
    /// [`Engine::prepare`], substituting `Expr::Placeholder(n)`
    /// nodes for the corresponding [`Value`] in `params` (1-based
    /// per PG: `$1` → `params[0]`). Bind-time string parameters
    /// are decoded into typed `Value`s by the pgwire layer before
    /// this call so the resulting AST hits the same execution
    /// path as a simple query — no SQL re-parse.
    ///
    /// Pgwire's `Execute` (E) message after a `Bind` (B) lands here.
    pub fn execute_prepared(
        &mut self,
        stmt: Statement,
        params: &[Value<'static>],
    ) -> Result<QueryResult, EngineError> {
        self.execute_prepared_with_cancel(stmt, params, CancelToken::none())
    }

    /// v7.37 (SPGS small-query bar) — borrow-based SELECT entry for
    /// the pgwire `Execute` hot path when the portal has no bound
    /// parameters. Skips both the AST clone the prepared path used
    /// to do at the pgwire call site AND the `substitute_
    /// placeholders` walk (a no-op when params are empty). Caller
    /// must already hold the engine write lock — read would be
    /// cleaner, but `current_tx` mutation keeps it `&mut`.
    /// 9.1.0 — open the wall-clock window `spg_stat_query` and the
    /// slow-query log are recorded from. `None` when there is no text
    /// to record under, or no clock to read.
    fn stat_window(&self, sql: Option<&str>) -> Option<i64> {
        sql.and(self.clock).map(|f| f())
    }

    /// 9.1.0 — close it. One place, so the three statement entry paths
    /// record the same way: the simple-query one, the extended
    /// protocol's, and the read-only prepared-SELECT fast paths.
    fn stat_record(&mut self, sql: Option<&str>, t0: Option<i64>, row_count: u64) {
        let (Some(text), Some(t0)) = (sql, t0) else {
            return;
        };
        let now = self.clock.map_or(t0, |f| f());
        let elapsed = now.saturating_sub(t0).max(0) as u64;
        let key = match self.stat_keys.touch(text) {
            Some(key) => alloc::sync::Arc::clone(key),
            None => {
                let key: alloc::sync::Arc<str> =
                    crate::query_stats::QueryStats::normalize_sql(text).into();
                self.stat_keys.insert(
                    String::from(text),
                    alloc::sync::Arc::clone(&key),
                    crate::query_stats::STAT_KEYS_PER_HANDLE,
                );
                key
            }
        };
        self.shared
            .query_stats
            .lock()
            .record_normalized(&key, elapsed, now as u64, row_count);
        if let (Some(threshold), Some(logger)) =
            (self.slow_query_threshold_us(), self.slow_query_logger)
            && elapsed >= threshold
        {
            logger(text, elapsed);
        }
    }

    pub fn execute_prepared_select_no_params(
        &mut self,
        stmt: &spg_sql::ast::SelectStatement,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        self.execute_prepared_select_no_params_as(stmt, cancel, None)
    }

    /// 9.1.0 — the same, told which text this statement is, so it
    /// reaches `spg_stat_query`. See [`Self::execute_prepared_in_as`].
    pub fn execute_prepared_select_no_params_as(
        &mut self,
        stmt: &spg_sql::ast::SelectStatement,
        cancel: CancelToken<'_>,
        sql: Option<&str>,
    ) -> Result<QueryResult, EngineError> {
        let start_us = self.stat_window(sql);
        let saved = self.current_tx;
        self.current_tx = Some(IMPLICIT_TX);
        // v7.38 Epic P (panic isolation) — Slice 3: route this read-only
        // prepared-SELECT hot path (pgwire `Execute` with no bound params)
        // through the SAME `catch_unwind` firewall as the write paths. A
        // panic in `exec_select_cancel` is caught inside the engine and
        // returned as `EngineError::Internal`, so it never unwinds through
        // the caller's engine `RwLock` write guard (poisoning it) or aborts
        // the process. This path is read-only, so the firewall's
        // `discard_tx_on_panic` is a no-op (no shadow / writer version to
        // drop) — exactly right: nothing to roll back, just catch + survive.
        // `exec_select_cancel` materialises its `QueryResult` synchronously,
        // so the whole result is produced inside the catch (statement
        // boundary only — no per-row cost).
        #[cfg(feature = "std")]
        let result = self.catch_stmt_panic(|s| s.exec_select_cancel(stmt, cancel));
        #[cfg(not(feature = "std"))]
        let result = self.exec_select_cancel(stmt, cancel);
        self.current_tx = saved;
        if let Ok(QueryResult::Rows { rows, .. }) = &result {
            let n = rows.len() as u64;
            self.stat_record(sql, start_us, n);
        }
        result
    }

    /// v7.37.17 — `SHOW <name>` / `SHOW ALL`. Extracted (r1058) so the
    /// READ-ONLY dispatcher can serve it too: the wire routes SHOW as a
    /// read, and its fallthrough (unknown-to-the-wire names) landed on
    /// `WriteRequired` instead of this answer.
    /// v7.40.12 — the whole of `SET TRANSACTION <modes>`, extracted so
    /// a nested `BEGIN <modes>` can run exactly the same thing.
    ///
    /// Measured on PG 18.6: `BEGIN` while a transaction is already open
    /// warns `there is already a transaction in progress` AND applies the
    /// modes, refusals included — `SELECT 1; BEGIN ISOLATION LEVEL
    /// SERIALIZABLE` reports `SET TRANSACTION ISOLATION LEVEL must be
    /// called before any query`, PG's own words for a statement the user
    /// spelled `BEGIN`. SPG warned and threw the modes away, so a
    /// `BEGIN READ ONLY` that landed inside an open transaction opened
    /// nothing read-only — and the pgwire multi-statement path wraps every
    /// script in one, which made `BEGIN READ ONLY; INSERT ...; COMMIT;`
    /// sent as a single script ACCEPT the write and commit it.
    fn apply_set_transaction(
        &mut self,
        modes: spg_sql::ast::TransactionModes,
    ) -> Result<QueryResult, EngineError> {
        // v7.39 — outside a transaction block PG WARNS and does
        // nothing. Measured on PG 18.6:
        //
        //     SET TRANSACTION ISOLATION LEVEL SERIALIZABLE;
        //     WARNING:  SET TRANSACTION can only be used in transaction blocks
        //     SHOW transaction_isolation;  ->  read committed
        //
        // SPG applied it to the session instead, so a bare
        // `SET TRANSACTION` silently changed every later
        // transaction — the opposite of PG, where it changes
        // nothing. `Session::warning`'s own doc comment names
        // `SET CONSTRAINTS` outside a transaction block as the
        // case it exists for; this is its sibling, and only one
        // of them had been wired.
        if !self
            .current_tx
            .is_some_and(|id| self.tx_catalogs.contains_key(&id))
        {
            self.warning("SET TRANSACTION can only be used in transaction blocks".into());
            return Ok(QueryResult::CommandOk {
                affected: 0,
                modified_catalog: false,
            });
        }
        // v7.37.17 (Phase E3) — PG rejects an isolation switch
        // after the transaction's first query (SQLSTATE 25001);
        // silently applying it to the remaining statements would
        // give a tx that is half one level, half another.
        //
        // v7.40.12 — but ONLY the isolation half, and only that
        // one plus the read-write half of a read-only block.
        // This refusal covered the whole statement, so
        // `BEGIN; SELECT 1; SET TRANSACTION READ ONLY` was
        // refused where PG answers `SET`. It had been invisible
        // over the wire because a canned `SELECT 1` never told
        // the engine a query had run, so the refusal fired for
        // nothing; fixing the counter is what exposed it.
        //
        // Measured on PostgreSQL 18.6, after a query in a block:
        //   SET TRANSACTION READ ONLY                 -> SET
        //   SET TRANSACTION READ WRITE (r/w block)    -> SET
        //   SET TRANSACTION READ WRITE (r/o block)    -> 25001
        //     "transaction read-write mode must be set before
        //      any query"
        //   SET TRANSACTION ISOLATION LEVEL <any>     -> 25001
        // Tightening is allowed at any point; only LOOSENING a
        // read-only transaction, and only changing the level,
        // are refused once a snapshot has been taken.
        let ran_a_query = self.current_tx.is_some_and(|tx_id| {
            self.tx_catalogs
                .get(&tx_id)
                .is_some_and(|st| st.stmts_run > 0)
        });
        if ran_a_query {
            if modes.isolation.is_some() {
                return Err(EngineError::Unsupported(
                    "SET TRANSACTION ISOLATION LEVEL must be called before any query".into(),
                ));
            }
            if modes.read_only == Some(false) && self.sess().current_tx_read_only {
                return Err(EngineError::Unsupported(
                    "transaction read-write mode must be set before any query".into(),
                ));
            }
            // PG's third rule, and its own wording. Measured:
            // `BEGIN; SELECT 1; SET TRANSACTION DEFERRABLE` ->
            // 25001. Unlike the read/write half this refuses in
            // BOTH directions, which is why it is not gated on
            // the current value.
            if modes.deferrable.is_some() {
                return Err(EngineError::Unsupported(
                    "SET TRANSACTION [NOT] DEFERRABLE must be called before any query".into(),
                ));
            }
        }
        // v7.40.12 — inside a SUBTRANSACTION, PG refuses two of
        // the three whatever the snapshot says, each with its own
        // wording, and all three 25001. Measured on PG 18.6, in
        // `BEGIN; SAVEPOINT sp; ...`:
        //
        //   ISOLATION LEVEL   must not be called in a subtransaction
        //   [NOT] DEFERRABLE  cannot be called within a subtransaction
        //   READ ONLY         accepted
        //   READ WRITE, in a read-only block
        //                     cannot set transaction read-write mode
        //                     inside a read-only transaction
        //
        // The savepoint has to be OPEN: after `RELEASE SAVEPOINT`
        // the switch is accepted again, and after `ROLLBACK TO
        // SAVEPOINT` it is not -- PG keeps the savepoint there,
        // and so does this stack. The snapshot rule above is
        // checked first, which is PG's order too: with a query
        // already run AND a savepoint open, PG reports the
        // "before any query" message.
        let in_subtransaction = self
            .current_tx
            .and_then(|tx_id| self.tx_catalogs.get(&tx_id))
            .is_some_and(|st| !st.savepoints.is_empty());
        if in_subtransaction {
            if modes.isolation.is_some() {
                return Err(EngineError::Unsupported(
                    "SET TRANSACTION ISOLATION LEVEL must not be called in a \
                     subtransaction"
                        .into(),
                ));
            }
            if modes.deferrable.is_some() {
                return Err(EngineError::Unsupported(
                    "SET TRANSACTION [NOT] DEFERRABLE cannot be called within a \
                     subtransaction"
                        .into(),
                ));
            }
            if modes.read_only == Some(false) && self.sess().current_tx_read_only {
                return Err(EngineError::Unsupported(
                    "cannot set transaction read-write mode inside a read-only \
                     transaction"
                        .into(),
                ));
            }
        }
        if let Some(isolation) = modes.isolation {
            self.sess_mut().current_isolation_level = isolation;
        }
        // v7.39 — the read/write half of the same statement. It was
        // parsed and dropped with the rest of the clause.
        if let Some(ro) = modes.read_only {
            self.sess_mut().current_tx_read_only = ro;
        }
        // v7.40.12 — the DEFERRABLE third of the same clause.
        if let Some(d) = modes.deferrable {
            self.sess_mut().current_tx_deferrable = d;
        }
        // v7.40.12 — and the slot copies other connections read.
        if let Some(tx_id) = self.current_tx {
            let (iso, ro, def) = (
                self.sess().current_isolation_level,
                self.sess().current_tx_read_only,
                self.sess().current_tx_deferrable,
            );
            if let Some(st) = self.tx_catalogs.get_mut(&tx_id) {
                st.isolation = iso;
                st.read_only = ro;
                st.deferrable = def;
            }
        }
        let isolation = self.sess().current_isolation_level;
        // v7.37.17 (Phase E2) — inside an open tx, switching to
        // RR/SER BEFORE the first query freezes the tx's view by
        // caching a snapshot now (PG allows the switch until the
        // first query; the RC rebase keys off cached_snapshot).
        // Switching (back) to RC/RU clears it so the rebase
        // resumes.
        if let Some(tx_id) = self.current_tx
            && self.tx_catalogs.contains_key(&tx_id)
        {
            let cache = match isolation {
                spg_sql::ast::IsolationLevel::RepeatableRead
                | spg_sql::ast::IsolationLevel::Serializable => Some(self.current_snapshot()),
                spg_sql::ast::IsolationLevel::ReadUncommitted
                | spg_sql::ast::IsolationLevel::ReadCommitted => None,
            };
            if let Some(st) = self.tx_catalogs.get_mut(&tx_id) {
                st.cached_snapshot = cache;
            }
        }
        if let Some(tx_id) = self.current_tx {
            self.publish_tx(tx_id);
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        })
    }
    pub(crate) fn exec_show_parameter(
        &self,
        name: alloc::string::String,
    ) -> Result<QueryResult, EngineError> {
        use spg_storage::{Row, Value};
        // v7.37.17 (17.6 sibling) — `SHOW ALL` returns a
        // (name, setting, description) triple for every
        // parameter SPG knows about. PG's shape is the same.
        // Emitting a fixed curated inventory here keeps the
        // client shape stable without wire-tapping every
        // per-session parameter.
        // v7.38 (read01 P3.20/P3.23) — SHOW reads the same canonical
        // GUC inventory as pg_settings, so `SHOW <name>` / `SHOW ALL`
        // and pg_settings never disagree on which params exist.
        let canon = crate::system_catalog::canonical_gucs();
        let effective = |n: &str, boot: &str| -> alloc::string::String {
            self.sess()
                .session_params
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(n))
                .map(|(_, v)| v.clone())
                .unwrap_or_else(|| boot.into())
        };
        if name.eq_ignore_ascii_case("all") {
            let cols = crate::system_catalog::show_parameter_columns(&name);
            let mut rows: Vec<Row> = Vec::new();
            // Dynamic params outside the static canonical table.
            rows.push(Row::new(alloc::vec![
                Value::text(alloc::string::String::from("transaction_isolation")),
                Value::text(alloc::string::String::from(
                    self.sess().current_isolation_level.as_pg_str(),
                )),
                Value::text(alloc::string::String::from(
                    "Shows the current transaction's isolation level.",
                )),
            ]));
            // v7.38.18 (C5) — `is_superuser` is deliberately NOT here.
            // PG 18.4 answers `SHOW is_superuser` with `on` and has no
            // row for it in `pg_settings`, so `SHOW ALL` does not list
            // it either — measured, and the single reason SPG returned
            // 399 rows against PG's 398 after this list was completed.
            // `SHOW is_superuser` still answers, below, exactly as PG's
            // does.
            // v7.38.18 (C5) — every parameter PG 18.4 has, and PG's own
            // one-line description in the third column. It used to be
            // thirty-three rows carrying the CATEGORY under a heading
            // that says `description`, which is neither PG's count nor
            // PG's content. SPG's own list wins where the two overlap,
            // because its value for `work_mem` is the real one.
            for (n, boot, cat, _, _) in canon {
                let d = crate::guc_catalog::guc_short_desc(n).unwrap_or(*cat);
                rows.push(Row::new(alloc::vec![
                    Value::text(alloc::string::String::from(*n)),
                    Value::text(effective(n, boot)),
                    Value::text(alloc::string::String::from(d)),
                ]));
            }
            for &(n, _, human, _, _, _, _, d) in crate::guc_catalog::PG_GUC_CONTEXTS {
                if canon.iter().any(|(c, ..)| (*c).eq_ignore_ascii_case(n)) {
                    continue;
                }
                // ...nor the two pushed above with live values. PG has
                // rows for both, so without this `SHOW ALL` returned 400
                // where PG returns 398, with two names twice.
                if rows
                    .iter()
                    .take(1)
                    .any(|r| matches!(&r.values[0], Value::Text(t) if t.eq_ignore_ascii_case(n)))
                {
                    continue;
                }
                rows.push(Row::new(alloc::vec![
                    Value::text(alloc::string::String::from(n)),
                    Value::text(effective(n, human)),
                    Value::text(alloc::string::String::from(d)),
                ]));
            }
            // PG lists them in name order and a client reading `SHOW ALL`
            // as a table sees that order; the two lists above are each
            // sorted but interleave.
            rows.sort_by_key(|r| match &r.values[0] {
                Value::Text(t) => alloc::string::String::from(t.as_ref()),
                other => alloc::format!("{other:?}"),
            });
            return Ok(QueryResult::Rows {
                columns: cols,
                rows,
            });
        }
        // v7.38.18 (C12) — `SHOW WARNINGS`, MySQL's diagnostics area.
        //
        // Non-strict `sql_mode` bends a value that would not fit — the
        // bending has been byte-for-byte MySQL's since v7.39 round 470
        // — and MySQL TELLS you it did. Until now SPG bent the value
        // silently, so an application that checks after an insert had
        // no way to learn its data had been changed.
        //
        // Three columns, named and ordered as MySQL returns them.
        // Reading does not clear: only the next warning-generating
        // statement does.
        // MySQL-only. PostgreSQL 18.4 answers `ERROR: unrecognized
        // configuration parameter "warnings"`, and a PG session must
        // keep getting that: a compatibility surface that leaks into
        // the other dialect is a divergence of its own, and I put one
        // there for a few minutes before checking.
        // v7.38.18 (C12) — `SHOW COUNT(*) WARNINGS`, the size of that
        // same diagnostics area. MySQL 9 answers it with one row of one
        // column NAMED `@@session.warning_count`, which is the name a
        // client library keys on; the parser folds the whole phrase to
        // this one sentinel so no GUC can collide with it. Same dialect
        // gate as `SHOW WARNINGS` above, for the same reason.
        if self.sess().speaks_mysql && name.eq_ignore_ascii_case("count(*) warnings") {
            let cols = crate::system_catalog::show_parameter_columns(&name);
            let n = i64::try_from(self.sess().mysql_warnings.len()).unwrap_or(i64::MAX);
            return Ok(QueryResult::Rows {
                columns: cols,
                rows: alloc::vec![Row::new(alloc::vec![Value::BigInt(n)])],
            });
        }

        if self.sess().speaks_mysql && name.eq_ignore_ascii_case("warnings") {
            let cols = crate::system_catalog::show_parameter_columns(&name);
            let rows: Vec<Row> = self
                .sess()
                .mysql_warnings
                .iter()
                .map(|w| {
                    Row::new(alloc::vec![
                        Value::text(w.level),
                        Value::Int(i32::from(w.code)),
                        Value::text(w.message.clone()),
                    ])
                })
                .collect();
            return Ok(QueryResult::Rows {
                columns: cols,
                rows,
            });
        }

        let value: alloc::string::String = match name.to_ascii_lowercase().as_str() {
            // v7.39 — the FOURTH surface, and the one my own count of
            // this defect missed: `SHOW transaction_isolation` read the
            // raw field, which outside a transaction is whatever the
            // last one left rather than the session default. The pin
            // found it, which is the argument for pinning agreement
            // between surfaces instead of any one value.
            "transaction_isolation" => {
                alloc::string::String::from(self.current_isolation_level().as_pg_str())
            }
            // v7.39 — measured on PG 18.6: `off` by default, `on` inside
            // `BEGIN READ ONLY`, `on` outside any transaction once
            // `default_transaction_read_only` is set, and `off` again
            // after. Both report surfaces are wired in the same change;
            // wiring one and leaving its sibling is the shape this
            // version keeps finding.
            "transaction_read_only" => {
                alloc::string::String::from(if self.transaction_read_only() {
                    "on"
                } else {
                    "off"
                })
            }
            // v7.40.12 — the DEFERRABLE sibling of the two above, and
            // wrong for the same reason: the clause was parsed and
            // dropped. Measured on PG 18.6: `off` by default, `on`
            // inside `BEGIN DEFERRABLE`, `off` again after it ends.
            "transaction_deferrable" => {
                alloc::string::String::from(if self.transaction_deferrable() {
                    "on"
                } else {
                    "off"
                })
            }
            "is_superuser" => alloc::string::String::from("on"),
            // v7.40.12 — PG answers `SHOW session_authorization` with the
            // LOGIN identity, and has no `pg_settings` row for it — the
            // same shape as `is_superuser` directly above, measured on
            // PG 18.6 (`SHOW session_authorization` -> testuser, and
            // `SELECT … FROM pg_settings WHERE name='session_authorization'`
            // -> no rows). SPG answered `unrecognized configuration
            // parameter` while `SELECT session_user` on the same
            // connection answered correctly: one identity, two surfaces,
            // one of them denying the name exists.
            "session_authorization" => alloc::string::String::from(self.session_user()),
            _ => {
                // Canonical GUC? report the session override or its
                // boot default. Otherwise a user-set custom GUC, or a
                // recognised-name error pointing at pg_settings.
                if let Some((_, boot, ..)) =
                    canon.iter().find(|(n, ..)| n.eq_ignore_ascii_case(&name))
                {
                    effective(&name, boot)
                } else if let Some(v) = self.session_param(&name) {
                    alloc::string::String::from(v)
                } else if let Some(boot) = crate::guc_catalog::guc_boot_value(&name) {
                    // v7.39 (round 534) — a parameter PG18 knows but
                    // SPG does not model reports its compiled-in
                    // default. `SHOW random_page_cost` printed
                    // nothing at all before, and `SHOW fsync` with
                    // it.
                    alloc::string::String::from(boot)
                } else {
                    // v7.39 — PG's wording. SPG's own sentence was more
                    // helpful and matched nothing: a client that
                    // recognises `unrecognized configuration parameter`
                    // saw a stranger, and SHOW disagreed with SET about
                    // the same name.
                    return Err(EngineError::Unsupported(alloc::format!(
                        "unrecognized configuration parameter \"{}\"",
                        name.to_ascii_lowercase()
                    )));
                }
            }
        };
        Ok(QueryResult::Rows {
            // v7.40.11 — through the shared shape, so the column Describe
            // names and the column Execute sends are one answer, and both
            // carry the GUC's canonical spelling.
            columns: crate::system_catalog::show_parameter_columns(&name),
            rows: alloc::vec![Row::new(alloc::vec![Value::text(value)])],
        })
    }

    /// v7.37 — streaming SELECT for the pgwire `Execute` hot path.
    /// Emits one `StreamItem::Header(cols)` then one
    /// `StreamItem::Row(&[&Value])` per surviving row. Returns the
    /// total row count for the `CommandComplete` tag.
    ///
    /// For shapes where the engine can stream directly (non-aggregate
    /// join projection of bound columns, no ORDER BY / DISTINCT / etc.)
    /// no `Vec<Row<'static>>` is materialised — cell references come straight
    /// out of the source tables. For non-streamable shapes the engine
    /// runs the full `exec_select_cancel`, then walks the materialised
    /// `Vec<Row<'static>>` driving the same emit callback (no engine-side win,
    /// but pgwire dispatches every Execute through one path).
    pub fn execute_prepared_select_streaming<F>(
        &mut self,
        stmt: &spg_sql::ast::SelectStatement,
        cancel: CancelToken<'_>,
        emit: F,
    ) -> Result<usize, EngineError>
    where
        F: FnMut(StreamItem<'_>) -> Result<(), EngineError>,
    {
        self.execute_prepared_select_streaming_as(stmt, cancel, emit, None)
    }

    /// 9.1.0 — the same, told which text this statement is, so it
    /// reaches `spg_stat_query`. This is the path a driver's
    /// parameterless SELECT takes, so without it the view saw none of
    /// them. See [`Self::execute_prepared_in_as`].
    pub fn execute_prepared_select_streaming_as<F>(
        &mut self,
        stmt: &spg_sql::ast::SelectStatement,
        cancel: CancelToken<'_>,
        mut emit: F,
        sql: Option<&str>,
    ) -> Result<usize, EngineError>
    where
        F: FnMut(StreamItem<'_>) -> Result<(), EngineError>,
    {
        let start_us = self.stat_window(sql);
        let saved = self.current_tx;
        self.current_tx = Some(IMPLICIT_TX);
        // 9.2.0 — the same question every statement entry asks; a SELECT
        // can call a function that writes.
        if self.world.is_shared()
            && !self.runs_in_a_read_section(&mut Statement::Select(stmt.clone()))
        {
            self.current_tx = saved;
            return Err(EngineError::NeedsWriteSection);
        }
        // v7.38 Epic P (panic isolation) — Slice 3: route the streaming
        // read-only SELECT hot path through the SAME `catch_unwind` firewall.
        //
        // Catch SCOPE (verified): `exec_select_streaming` uses a *push*
        // model — it drives the caller's `emit` callback synchronously via
        // `?` for the header and every row (both the true-streaming
        // `try_exec_joined_streaming` fast path and the materialising
        // fall-back), and only returns once the whole result has been
        // emitted. It does NOT hand a lazy iterator back to the wire layer to
        // pull rows from later. Therefore a panic in the per-row streaming
        // phase unwinds *inside* this call and IS caught by wrapping the one
        // `exec_select_streaming` call — the entire streaming phase is
        // covered, not just setup. This is a single statement-boundary catch
        // (the `catch_unwind` landing pad is armed once, the whole emit loop
        // runs inside it) — NOT a per-row catch, so there is no hot-path cost.
        // Read-only, so `discard_tx_on_panic` is a no-op (correct: nothing to
        // roll back). A panic caught mid-stream (after some rows were encoded
        // into the wire buffer) leaves the same partial-`wbuf` + `Err` state
        // the wire layer already handles when `emit` itself returns `Err`
        // mid-stream, so no new torn-state concern is introduced.
        #[cfg(feature = "std")]
        let inner = self.catch_stmt_panic(|s| s.exec_select_streaming(stmt, cancel, &mut emit));
        #[cfg(not(feature = "std"))]
        let inner = self.exec_select_streaming(stmt, cancel, &mut emit);
        self.current_tx = saved;
        if let Ok(n) = &inner {
            let n = *n as u64;
            self.stat_record(sql, start_us, n);
        }
        inner
    }

    /// v7.37 — internal streaming dispatcher. Phase 1: fall-back path
    /// only — runs the materialising `exec_select_cancel`, then drives
    /// the emit callback from the resulting `Vec<Row<'static>>`. Phase 2 will
    /// add a true streaming path for the joined-projection shape.
    fn exec_select_streaming<F>(
        &mut self,
        stmt: &spg_sql::ast::SelectStatement,
        cancel: CancelToken<'_>,
        emit: &mut F,
    ) -> Result<usize, EngineError>
    where
        F: FnMut(StreamItem<'_>) -> Result<(), EngineError>,
    {
        // v7.37 — true-streaming fast path for joined-non-aggregate
        // projection of bound columns. Skips `Vec<Row<'static>>` + per-cell
        // `.cloned()` (about 4 ms saved on the 25 k-row PROJ shape).
        // Unresolved subqueries / pull-up shapes / non-streamable
        // structure (ORDER BY, DISTINCT, …) fall through to the
        // materialising path.
        if !crate::subquery::expr_tree_has_subquery(stmt) {
            if let Some(n) = self.try_exec_joined_streaming(stmt, cancel, emit)? {
                return Ok(n);
            }
        }
        // Fall-back: materialise then iterate.
        let QueryResult::Rows { columns, rows } = self.exec_select_cancel(stmt, cancel)? else {
            return Err(EngineError::Unsupported(alloc::string::String::from(
                "streaming SELECT got a non-Rows result",
            )));
        };
        emit_materialised(&columns, &rows, cancel, emit)
    }
}

/// Hand an already-materialised result to a streaming consumer: one
/// `Header`, then every row, checking for cancellation as it goes.
///
/// v7.37 (round 824) — this loop existed three times, in
/// `exec_select_streaming` and twice in the read-only entry points, and
/// none of the three checked cancellation. A `statement_timeout` — and
/// `CancelRequest`, which shares the token — therefore did not bound any
/// shape the streaming path declines: arithmetic and function
/// projections, `ORDER BY`, `DISTINCT`. Measured over 200k rows of 200
/// bytes under a 120ms timeout, every one of them ran to completion,
/// all 200000 rows, no error.
///
/// The loop reads like the cheap half of the work, since the rows
/// already exist. It is not: handing them to `emit` is what encodes them
/// and pushes them at the socket, and that is most of the elapsed time
/// (first row out at 30ms of 400ms). So the interruption a client asked
/// for never happened, and it never happened for the shapes most likely
/// to need it.
///
/// It is one function now so that the next copy cannot go missing the
/// check — which is how all three came to be missing it.
pub(crate) fn emit_materialised<F>(
    columns: &[ColumnSchema],
    rows: &[spg_storage::Row<'static>],
    cancel: CancelToken<'_>,
    emit: &mut F,
) -> Result<usize, EngineError>
where
    F: FnMut(StreamItem<'_>) -> Result<(), EngineError>,
{
    emit(StreamItem::Header(columns))?;
    let mut cell_refs: Vec<&Value> = Vec::with_capacity(columns.len());
    for (i, row) in rows.iter().enumerate() {
        // Same cadence as the streaming path's own check.
        if i.is_multiple_of(256) {
            cancel.check()?;
        }
        cell_refs.clear();
        for v in &row.values {
            cell_refs.push(v);
        }
        emit(StreamItem::Row(RowCells::Refs(&cell_refs)))?;
    }
    Ok(rows.len())
}

/// One row's cells, in whichever shape the producer already holds them.
///
/// The channel used to be `&[&Value]` only, which cost a `Vec<&Value>`
/// per row at the two producers that build their cells into a
/// contiguous buffer: they had a `&[Value]` in hand and collected a
/// second vector of pointers into it purely to satisfy the type. That
/// is one heap allocation and one free per row — measured at 400k rows
/// (round 957) as **9 ns/row**, which on a narrow scan was 54-56% of
/// the whole walk and on a wide one 8-19%.
///
/// The reason it could not simply reuse one buffer is that the values
/// buffer is refilled each row, so any pointers into it die at the top
/// of the next iteration; only an owner of the storage (the
/// materialising path, whose rows outlive the loop) can hoist the
/// pointer vector out. Handing the contiguous slice over directly
/// removes the question instead of answering it.
///
/// `Refs` stays for producers whose cells really are scattered (a join
/// projecting out of several rows).
#[derive(Debug, Clone, Copy)]
pub enum RowCells<'a> {
    Refs(&'a [&'a Value<'static>]),
    Values(&'a [Value<'static>]),
}

impl<'a> RowCells<'a> {
    pub fn len(&self) -> usize {
        match self {
            RowCells::Refs(v) => v.len(),
            RowCells::Values(v) => v.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, i: usize) -> Option<&'a Value<'static>> {
        match self {
            RowCells::Refs(v) => v.get(i).copied(),
            RowCells::Values(v) => v.get(i),
        }
    }
}

/// v7.37 — one item in the streaming SELECT emit channel. The
/// engine yields exactly one `Header` (before any row) then zero
/// or more `Row`s. Pgwire (or any other consumer) decides how to
/// turn those into wire bytes.
#[derive(Debug)]
pub enum StreamItem<'a> {
    Header(&'a [ColumnSchema]),
    Row(RowCells<'a>),
}

impl Engine {
    /// v7.17.0 Phase 2.3 — prepared-statement entry that honors a
    /// caller-supplied `CancelToken`. Mirrors `execute_prepared`'s
    /// `current_tx` save/restore so the extended-query path stays
    /// transactionally consistent with the simple-query path.
    /// v7.39 (round 280) — `CREATE STATISTICS`.
    fn exec_create_statistics(
        &mut self,
        name: String,
        if_not_exists: bool,
        kinds: alloc::vec::Vec<String>,
        columns: alloc::vec::Vec<String>,
        table: String,
    ) -> Result<QueryResult, EngineError> {
        if columns.len() < 2 {
            return Err(EngineError::Unsupported(String::from(
                "extended statistics require at least 2 columns",
            )));
        }
        if self.active_catalog().get(&table).is_none() {
            return Err(EngineError::Unsupported(alloc::format!(
                "relation \"{table}\" does not exist"
            )));
        }
        // PG's default kind set is all three.
        let kinds = if kinds.is_empty() {
            alloc::vec![String::from("d"), String::from("f"), String::from("m")]
        } else {
            kinds
        };
        let def = spg_storage::StatisticsExtDef {
            name: name.clone(),
            table,
            kinds,
            columns,
        };
        let cat = self.active_catalog_mut();
        if let Err(taken) = cat.create_statistics_ext(def) {
            if if_not_exists {
                return Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: false,
                });
            }
            return Err(EngineError::Unsupported(alloc::format!(
                "statistics object \"{taken}\" already exists"
            )));
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: true,
        })
    }

    /// v7.39 (round 280) — `DROP STATISTICS`.
    fn exec_drop_statistics(
        &mut self,
        name: &str,
        if_exists: bool,
    ) -> Result<QueryResult, EngineError> {
        let dropped = self.active_catalog_mut().drop_statistics_ext(name);
        if !dropped && !if_exists {
            return Err(EngineError::Unsupported(alloc::format!(
                "statistics object \"{name}\" does not exist"
            )));
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: dropped,
        })
    }

    /// v7.39 (round 277) — `PREPARE`. Session-scoped, and a duplicate
    /// name is an error in PG rather than a silent replace.
    fn exec_prepare(
        &mut self,
        name: String,
        param_types: alloc::vec::Vec<String>,
        body: Statement,
        source: String,
    ) -> Result<QueryResult, EngineError> {
        if self.sess().prepared_statements.contains_key(&name) {
            return Err(EngineError::Unsupported(alloc::format!(
                "prepared statement \"{name}\" already exists"
            )));
        }
        // v7.38.4 (sentori 6a, at their request) — PG refuses a PREPARE
        // whose parameter cannot be deduced consistently. Their
        // assert-stats upsert puts `$4` in a bigint column and again in
        // `CASE WHEN $4 > 0`, where the literal is integer: PG answers
        // "inconsistent types deduced for parameter $4". SPG let the
        // last context win silently.
        //
        // Only when the type was NOT declared. `PREPARE p (…, bigint, …)`
        // is accepted by PG and runs, and sqlx always declares — which is
        // why the statement works in their production and why refusing a
        // declared parameter would break every driver that does the
        // right thing.
        if let Some((n, first, second)) =
            crate::describe::conflicting_parameter_deductions(&body, self.active_catalog())
            && param_types.get((n as usize).saturating_sub(1)).is_none()
        {
            return Err(EngineError::Unsupported(alloc::format!(
                "inconsistent types deduced for parameter ${n} DETAIL: {first} versus {second}"
            )));
        }
        // v7.40.11 — PG runs parse analysis at PREPARE: `PREPARE p AS
        // SELECT * FROM no_such_table` is an error there (measured on
        // 18.6), and so is a statement naming a column no source has.
        // SPG accepted both and failed at EXECUTE instead. Same entry
        // point the wire's Parse uses, so the two cannot disagree about
        // which statements are preparable.
        self.describe_prepared_checked(&body)?;
        self.sess_mut().prepared_statements.insert(
            name,
            crate::PreparedSqlStatement {
                body,
                param_types,
                source,
            },
        );
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        })
    }

    /// v7.39 (round 277) — `EXECUTE`. The arguments evaluate as
    /// constants and splice into the body's `$N` placeholders through
    /// the same `execute_prepared_with_cancel` the extended-query path
    /// uses, so a SQL EXECUTE and a wire Bind take the identical route.
    /// 8.0.2 — the tag verb the statement prepared under `name` would
    /// answer with, for the wire's `CommandComplete`.
    ///
    /// `EXECUTE p` was tagged from the first word of the SQL TEXT, so
    /// it answered `EXECUTE`. PostgreSQL answers with the PREPARED
    /// statement's own tag, which is where a driver reads its row
    /// count from. Measured on PG 18.6 with a raw protocol client:
    ///
    /// ```text
    ///   EXECUTE <prepared INSERT>   PG `INSERT 0 1`   SPG `EXECUTE`
    ///   EXECUTE <prepared UPDATE>   PG `UPDATE 1`     SPG `EXECUTE`
    ///   EXECUTE <prepared DELETE>   PG `DELETE 1`     SPG `EXECUTE`
    ///   EXECUTE <prepared SELECT>   PG `SELECT 1`     SPG `SELECT 1`
    /// ```
    ///
    /// SELECT was already right because a row-returning result is
    /// tagged from its ROWS rather than from the text. So the gap was
    /// exactly the DML shapes, and exactly the ones whose tag carries a
    /// count: `cursor.rowcount` was unavailable for every prepared
    /// INSERT / UPDATE / DELETE. Reported by sentori as §3.25.
    ///
    /// Returns the VERB, not the whole tag: the count belongs to the
    /// caller, which is the only side that knows it.
    #[must_use]
    pub fn prepared_statement_verb(&self, name: &str) -> Option<&'static str> {
        use spg_sql::ast::Statement as S;
        let entry = self.sess().prepared_statements.get(name)?;
        Some(match &entry.body {
            S::Insert(_) => "INSERT",
            S::Update(_) => "UPDATE",
            S::Delete(_) => "DELETE",
            S::Merge(_) => "MERGE",
            S::Select(_) => "SELECT",
            _ => return None,
        })
    }

    fn exec_execute(
        &mut self,
        name: &str,
        args: &[spg_sql::ast::Expr],
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let Some(entry) = self.sess().prepared_statements.get(name) else {
            return Err(EngineError::Unsupported(alloc::format!(
                "prepared statement \"{name}\" does not exist"
            )));
        };
        let mut body = entry.body.clone();
        // 9.0.0 — the body was stored as parsed: `PREPARE` keeps the
        // statement, it does not run it. So it had reached none of the
        // pre-passes, and the clock fold is one of them:
        //
        //   PREPARE p AS SELECT now();
        //   EXECUTE p;                  ERROR: function now() does not exist
        //
        // PostgreSQL 18.6 answers with the clock of the EXECUTE, and a
        // second EXECUTE reads a later instant — so the fold belongs
        // here, at each execution, not once at PREPARE.
        self.preprocess(&mut body);
        let empty: alloc::vec::Vec<spg_storage::ColumnSchema> = alloc::vec::Vec::new();
        let ctx = self.ev_ctx(&empty, None);
        let blank = spg_storage::Row::new(alloc::vec::Vec::new());
        let mut params: alloc::vec::Vec<spg_storage::Value<'static>> =
            alloc::vec::Vec::with_capacity(args.len());
        for a in args {
            params.push(crate::eval::eval_expr(a, &blank, &ctx).map_err(EngineError::Eval)?);
        }
        self.execute_prepared_with_cancel(body, &params, cancel)
    }

    /// v7.39 (round 277) — `DEALLOCATE <name>` / `DEALLOCATE ALL`.
    /// Dropping a name that does not exist is an error in PG; ALL is
    /// unconditional.
    fn exec_deallocate(&mut self, name: Option<&str>) -> Result<QueryResult, EngineError> {
        match name {
            None => {
                self.sess_mut().prepared_statements.clear();
                Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: false,
                })
            }
            Some(n) => {
                if self.sess_mut().prepared_statements.remove(n).is_none() {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "prepared statement \"{n}\" does not exist"
                    )));
                }
                Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: false,
                })
            }
        }
    }

    pub fn execute_prepared_with_cancel(
        &mut self,
        stmt: Statement,
        params: &[Value<'static>],
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        self.execute_prepared_in_with_cancel(stmt, params, IMPLICIT_TX, cancel)
    }

    /// v7.39 (round 303, V22) — like [`Self::execute_prepared_with_cancel`]
    /// but binds the statement to an explicit transaction slot instead of
    /// the implicit one. The mysql-wire binary-protocol path uses this so a
    /// prepared INSERT/UPDATE lands in the connection's own `BEGIN`-opened
    /// transaction (and never collides with another connection on slot 0),
    /// mirroring what pgwire's `Bind`+`Execute` achieves by rendering
    /// bind-final SQL through [`Self::execute_in`].
    pub fn execute_prepared_in(
        &mut self,
        stmt: Statement,
        params: &[Value<'static>],
        tx_id: TxId,
    ) -> Result<QueryResult, EngineError> {
        self.execute_prepared_in_with_cancel(stmt, params, tx_id, CancelToken::none())
    }

    pub fn execute_prepared_in_with_cancel(
        &mut self,
        stmt: Statement,
        params: &[Value<'static>],
        tx_id: TxId,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        self.execute_prepared_in_as(stmt, params, tx_id, cancel, None)
    }

    /// 9.1.0 — the extended protocol's execute, told which text this
    /// statement is.
    ///
    /// `spg_stat_query` and the slow-query log are recorded by the
    /// simple-query path only, so neither could see a statement sent
    /// through Parse/Bind/Execute — which is how sqlx, asyncpg and most
    /// drivers send EVERYTHING. A per-statement timing view that covers
    /// the protocol an application does not use covers nothing, and it
    /// said so nowhere.
    ///
    /// The text is the PARSE message's, not the bind-final render: one
    /// entry per prepared statement, the way `pg_stat_statements`
    /// groups them, and no rendering cost on the hot path because the
    /// caller already holds it. `None` keeps the old behaviour for
    /// callers that have no text to give.
    pub fn execute_prepared_in_as(
        &mut self,
        mut stmt: Statement,
        params: &[Value<'static>],
        tx_id: TxId,
        cancel: CancelToken<'_>,
        sql: Option<&str>,
    ) -> Result<QueryResult, EngineError> {
        // 9.0.0 — one clock reading for this statement; see
        // `Engine::begin_statement`.
        let _stmt_clock = self.begin_statement();
        substitute_placeholders(&mut stmt, params)?;
        // 9.2.0 — with the parameters in place, their constant parts fold
        // (r1042): `fingerprint = 'fp' || $1` is `fingerprint = 'fp42'`,
        // which an index seeks. Folded only at Parse, while it still held
        // `$1`, it did not fold, and sentori's ingest scanned `issues`
        // and evaluated the predicate on every row of its first statement
        // (`SELECT … FOR UPDATE`, 0.28 ms against PostgreSQL's 0.07).
        crate::constfold::fold_statement(&mut stmt);
        // v7.16.0 — set `current_tx` for the duration of the
        // dispatch so the `exec_*` helpers see the right TX
        // slot (matches what `execute_in_with_cancel` does for
        // simple-query). Pre-v7.16 the simple-query path
        // worked because every public entry point routed
        // through `execute_in_with_cancel`; the prepared path
        // skipped the wrap and so its INSERTs/UPDATEs landed
        // in the no-tx default slot, silently invisible to a
        // BEGIN/COMMIT-bracketed flow. Caught by spg-sqlx's
        // first transaction-visibility test.
        let saved = self.current_tx;
        self.current_tx = Some(tx_id);
        // v7.38 Epic P (panic isolation) — Slice 2: route the
        // prepared / extended-query path (the one sqlx / asyncpg / most
        // drivers actually use via pgwire `Bind`+`Execute`) through the
        // SAME `catch_unwind` firewall as the simple-query path (Slice 1,
        // `execute_inner_catching`). A panic in an extended-protocol
        // statement is caught inside the engine, the in-flight tx is
        // rolled back (shared `discard_tx_on_panic`), and the caller sees
        // an ordinary `EngineError::Internal` — never a poisoned write
        // guard or an aborted process. `current_tx` is `Some(IMPLICIT_TX)`
        // for the duration, so a caught panic rolls back the right tx; the
        // `saved` restore below still runs because the catch converts the
        // unwind into a normal `Result` return.
        // 9.1.0 — the same wall-clock window the simple-query path
        // opens, so this protocol's statements reach `spg_stat_query`
        // and the slow-query log too.
        let start_us = self.stat_window(sql);
        let result = self.execute_stmt_catching(stmt, cancel);
        if let Ok(ok) = &result {
            let row_count: u64 = match ok {
                QueryResult::Rows { rows, .. } => rows.len() as u64,
                QueryResult::CommandOk { affected, .. } => *affected as u64,
            };
            self.stat_record(sql, start_us, row_count);
        }
        self.current_tx = saved;
        // r1059 — the r196 per-slot epoch witness, on THIS entry path
        // too. The bump lived only in `execute_in_with_cancel`, so an
        // autocommit write arriving over the extended protocol's
        // direct route moved the committed base with the epoch
        // unchanged; a concurrent RC transaction whose last rebase
        // matched the stale epoch then skipped its commit-time rebase
        // and installed its whole shadow — erasing the write. The
        // sqlx gate flaked ~1-in-6 on exactly this: DROP/CREATE
        // vanishing under a neighbouring transaction's COMMIT. Same
        // over-approximation as r196 (an extra rebase is only slower,
        // never wrong); large-object descriptors die at the same
        // boundary for the same per-slot reason (round 306).
        if !self.tx_catalogs.contains_key(&tx_id) {
            // In a read section the statement moved nothing.
            if !self.world.is_shared() {
                self.world.commit_epoch = self.world.commit_epoch.wrapping_add(1);
            }
            self.sess_mut().lo_descriptors.clear();
            self.sess_mut().lo_next_fd = 0;
        }
        result
    }

    /// v7.38 Epic P (panic isolation) — shared `catch_unwind` firewall
    /// (hosted `std` builds) used by every engine statement entry path: the
    /// simple-query ([`Self::execute_inner_catching`]), the prepared /
    /// extended-query ([`Self::execute_stmt_catching`]), and the read-only
    /// prepared-SELECT hot paths ([`Self::execute_prepared_select_no_params`]
    /// / [`Self::execute_prepared_select_streaming`]). Runs `run` under
    /// `catch_unwind`; a panic that unwinds out of statement execution is
    /// caught here and converted to [`EngineError::Internal`] after
    /// discarding the in-flight tx's shadow, so the caller sees a normal SQL
    /// error and the engine stays alive. This is the single place the
    /// rollback-on-panic policy lives — neither entry path reimplements it.
    ///
    /// **Why the post-catch engine state is consistent (COW shadow argument):**
    /// every uncommitted write of the panicked statement lives in
    /// `tx_catalogs[current_tx].catalog` — a per-tx *shadow* catalog that is
    /// only merged into the committed `self.world.catalog` at COMMIT (see
    /// `exec_commit`). The committed catalog is therefore never touched
    /// mid-statement, so dropping the shadow (mirroring `exec_rollback`)
    /// discards all half-applied work and leaves `self.world.catalog` exactly as it
    /// was before the statement. Redo-capture buffers live inside the
    /// shadow's tables and die with it, so no partial `RowChange` leaks into
    /// `last_redo` either (the caller publishes `last_redo` only on `Ok`).
    ///
    /// The `catch_unwind` closure holds `&mut self`; wrapping it in
    /// `AssertUnwindSafe` is sound precisely because of the above — the only
    /// caller-visible state a caught panic can leave behind is the discarded
    /// shadow, which is the correct rollback outcome, not a torn invariant.
    ///
    /// Generic over the closure's success type `T` so the read-only
    /// prepared-SELECT paths (which return a row count `usize`, not a
    /// `QueryResult`) reuse the *same* firewall — no second `catch_unwind`
    /// site. On those read-only paths `discard_tx_on_panic` is a no-op (a
    /// SELECT opens no shadow / writer version), which is the correct outcome:
    /// nothing to roll back, the point is purely to catch the unwind, return
    /// `Internal`, and leave the caller's write guard un-poisoned.
    #[cfg(feature = "std")]
    fn catch_stmt_panic<T>(
        &mut self,
        run: impl FnOnce(&mut Self) -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        extern crate std;
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(self)));
        match caught {
            Ok(result) => result,
            Err(payload) => {
                // The panic unwound past every `?`-return in the executor.
                // `current_tx` is Some here (set by the caller); roll that tx
                // back by discarding its shadow. A statement that panicked in
                // autocommit before any shadow was opened simply has nothing
                // to drop (`discard_tx_on_panic` is infallible).
                let tx_id = self.current_tx.unwrap_or(IMPLICIT_TX);
                self.discard_tx_on_panic(tx_id);
                Err(panic_payload_to_engine_error(payload.as_ref()))
            }
        }
    }

    /// v7.38 Epic P (panic isolation) — simple-query path wrapper: run
    /// [`Self::execute_inner_with_cancel`] behind the shared
    /// [`Self::catch_stmt_panic`] firewall.
    #[cfg(feature = "std")]
    fn execute_inner_catching(
        &mut self,
        sql: &str,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        self.catch_stmt_panic(|s| s.execute_inner_with_cancel(sql, cancel))
    }

    /// `no_std` variant — there is no unwinding runtime, so statement
    /// execution runs directly with no catch.
    #[cfg(not(feature = "std"))]
    fn execute_inner_catching(
        &mut self,
        sql: &str,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        self.execute_inner_with_cancel(sql, cancel)
    }

    /// v7.38 Epic P (panic isolation) — Slice 2: prepared / extended-query
    /// path wrapper. The extended-protocol path already holds a resolved
    /// [`Statement`] (no re-parse), so it cannot reuse the `&str`-taking
    /// [`Self::execute_inner_catching`]; instead it runs
    /// [`Self::execute_stmt_with_cancel`] behind the SAME shared
    /// [`Self::catch_stmt_panic`] firewall — identical rollback + error
    /// semantics, zero duplicated policy.
    #[cfg(feature = "std")]
    fn execute_stmt_catching(
        &mut self,
        stmt: Statement,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        self.catch_stmt_panic(|s| s.execute_top_level(stmt, cancel))
    }

    /// `no_std` variant — there is no unwinding runtime, so statement
    /// execution runs directly with no catch.
    #[cfg(not(feature = "std"))]
    fn execute_stmt_catching(
        &mut self,
        stmt: Statement,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        self.execute_top_level(stmt, cancel)
    }

    /// 9.2.0 (S1/S2) — a statement a host asked the engine to run, as
    /// opposed to one a trigger, a function or a cursor runs inside it:
    /// what it leaves for the host's log is set here, once.
    fn execute_top_level(
        &mut self,
        mut stmt: Statement,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        self.committed_row_changes = None;
        self.statement_undo = None;
        // An autocommit statement's writer version is its own: the
        // extended protocol's entry kept the last statement's, so every
        // autocommit statement a connection sent that way wrote under one
        // version — and a failed one aborted it under rows already
        // committed.
        self.release_statement_fk_claims();
        self.stmt_writer_version = None;
        self.rel_lock_waiting
            .store(false, core::sync::atomic::Ordering::Relaxed);
        debug_assert!(
            self.prepared_commit.is_none(),
            "a prepared COMMIT was never finished"
        );
        self.commit_may_split = core::mem::take(&mut self.split_commit_requested);
        let as_rows =
            core::mem::take(&mut self.row_redo_requested) && self.autocommit_logs_rows(&mut stmt);
        let result = self.execute_stmt_with_cancel(stmt, cancel);
        // 9.2.0 — the rows a first run matched, the note that it waits and
        // what it holds meanwhile are kept only while the statement waits
        // to run again; asked here, where the statement ends, not where a
        // trigger's or a function's statement inside it does.
        if !matches!(result, Err(EngineError::LockWouldBlock)) {
            self.clear_epq();
            self.end_waiting_statement();
        }
        self.commit_may_split = false;
        if as_rows {
            self.capture_autocommit_rows(result.is_ok());
        }
        result
    }

    /// v7.38 Epic P — discard an in-flight tx's shadow after a caught panic,
    /// mirroring the state cleanup of [`Engine::exec_rollback`] but
    /// infallibly. Drops the shadow catalog, marks the tx's writer version
    /// aborted, and releases its row locks. Leaves the committed
    /// `self.world.catalog` untouched (the COW model kept every uncommitted change
    /// inside the shadow), so this is a full rollback of the panicked
    /// statement's work.
    #[cfg(feature = "std")]
    fn discard_tx_on_panic(&mut self, tx_id: TxId) {
        self.abandon_tx(tx_id);
        // Per-statement scratch: reset so no stale writer version leaks into
        // the next statement (the caller also restores the saved value).
        self.stmt_writer_version = None;
    }

    fn execute_inner_with_cancel(
        &mut self,
        sql: &str,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        cancel.check()?;
        // 9.2.0 (N3) — the parse `row_section_targets` already did.
        let stmt = match self.preparsed.take() {
            Some((text, stmt)) if text == sql => stmt,
            _ => self.prepare(sql)?,
        };
        // v6.5.1 — wrap the executor with a wall-clock window so we
        // can record into spg_stat_query. Skip when the engine has
        // no clock attached (no_std embedded callers).
        let start_us = self.clock.map(|f| f());
        let result = self.execute_top_level(stmt, cancel);
        if let (Some(t0), Ok(ok)) = (start_us, &result) {
            let now = self.clock.map_or(t0, |f| f());
            let elapsed = now.saturating_sub(t0).max(0) as u64;
            // v7.37.22 (22.9) — count rows produced (SELECT) or
            // affected (INSERT/UPDATE/DELETE) so pg_stat_statements'
            // `rows` column populates accurately.
            let row_count: u64 = match ok {
                QueryResult::Rows { rows, .. } => rows.len() as u64,
                QueryResult::CommandOk { affected, .. } => *affected as u64,
            };
            self.shared
                .query_stats
                .lock()
                .record_with_rows(sql, elapsed, now as u64, row_count);
            // v6.5.6 — slow-query log: fire callback when elapsed
            // exceeds the configured floor.
            if let (Some(threshold), Some(logger)) =
                (self.slow_query_threshold_us(), self.slow_query_logger)
                && elapsed >= threshold
            {
                logger(sql, elapsed);
            }
        }
        result
    }

    /// v7.38 (read01 P3.26) — transaction-abort firewall around the raw
    /// statement dispatch. After a statement fails inside an explicit
    /// transaction PG aborts the whole block: every later statement except
    /// COMMIT / ROLLBACK / ROLLBACK TO SAVEPOINT is rejected, and a COMMIT
    /// is downgraded to a ROLLBACK so no partial work slips through. We
    /// mirror that here so both the embedded engine and the wire server
    /// enforce it uniformly.
    pub(crate) fn execute_stmt_with_cancel(
        &mut self,
        stmt: Statement,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        self.ran_as_rollback = false;
        // v7.39 (round 298) — ask THIS transaction, not "is any
        // transaction anywhere aborted".
        if self.current_tx_aborted() {
            match stmt {
                Statement::Rollback | Statement::RollbackToSavepoint(_) => {}
                // PG performs a ROLLBACK for a COMMIT in an aborted tx —
                // which takes back rows in the committed tables, alone.
                Statement::Commit if self.world.is_shared() => {
                    return Err(EngineError::NeedsWriteSection);
                }
                Statement::Commit => {
                    let r = self.dispatch_stmt_inner(Statement::Rollback, cancel);
                    self.set_current_tx_aborted(false);
                    self.ran_as_rollback = r.is_ok();
                    return r;
                }
                _ => return Err(EngineError::InFailedTransaction),
            }
        }
        // 9.2.0 — in a read section, a statement that would write the
        // committed database is sent back before it does anything, and
        // does not abort the transaction (it did not fail; it will run
        // again, alone). See `section_safety`.
        let mut stmt = stmt;
        // 9.2.0 — classified once, for every question below that asks.
        let mut facts: Option<crate::section_safety::SectionFacts> = None;
        if self.world.is_shared() {
            let f = facts.get_or_insert_with(|| self.section_facts(&mut stmt));
            if !self.runs_in_a_read_section_with(&stmt, f) {
                // 9.2.0 (N4) — an in-place transaction's write of rows it
                // stamps needs only the tables it writes, not the
                // database. Outside a transaction the commit queue asks
                // before it runs (`row_section_targets`).
                return Err(match self.own_open_tx() {
                    Some(_) => self
                        .row_section_keys_with(f)
                        .map_or(EngineError::NeedsWriteSection, EngineError::NeedsRowSection),
                    None => EngineError::NeedsWriteSection,
                });
            }
        }
        // 9.2.0 (N3) — a row section writes only the tables it latched.
        if let Some(latched) = self
            .world
            .latched_tables()
            .or(self.alone_rows.as_deref())
            .map(<[String]>::to_vec)
        {
            let f = facts.get_or_insert_with(|| self.section_facts(&mut stmt));
            if !self.fits_the_row_section_with(&stmt, f, &latched) {
                return Err(EngineError::NeedsWriteSection);
            }
        }
        // 9.2.0 (S1) — a row-redo transaction's statement that runs alone
        // is one its rows cannot describe: the rows so far are handed to
        // the host, which logs them ahead of this statement, and the
        // transaction is logged as statements from here on.
        // (A statement that can be said as rows stays in row redo: an
        // in-place transaction runs its writes alone too.)
        if self.world.is_write_section()
            && !matches!(stmt, Statement::Commit | Statement::Rollback)
            && self.own_tx_row_redo()
            && self.needs_statement_log_with(
                facts.get_or_insert_with(|| self.section_facts(&mut stmt)),
            )
        {
            self.hand_over_row_redo()?;
        }
        // 9.2.0 (N4) — what an in-place transaction cannot do in place, it
        // does on a copy from here on.
        if self.own_tx_in_place()
            && !self.stays_in_place_with(facts.get_or_insert_with(|| self.section_facts(&mut stmt)))
        {
            self.leave_in_place();
        }
        // 9.2.0 — the table locks it takes, before it reads or writes
        // anything (see `table_locks`).
        self.take_statement_locks(&stmt)?;
        // 9.2.0 — the clock, read now, in the transaction this statement
        // runs in (a prepared statement keeps its clock calls; see
        // `prepare`).
        if self.fold_clock_calls(&mut stmt) {
            crate::constfold::fold_statement(&mut stmt);
        }
        let is_rollback_to_savepoint = matches!(stmt, Statement::RollbackToSavepoint(_));
        // 9.2.0 — MySQL undoes a failed statement and keeps the
        // transaction (measured on 9.7: `BEGIN; INSERT 1; INSERT 1
        // (duplicate); INSERT 2; COMMIT` commits 1 and 2). SPG aborted the
        // whole block, PostgreSQL's rule, so the COMMIT rolled back rows
        // the client had been told were inserted.
        let statement_image = self.mysql_statement_image(&stmt);
        // v7.37.17 (Phase E2) — READ COMMITTED per-statement visibility:
        // classify (the statement moves into dispatch below), rebase the
        // open RC tx's shadow onto the latest committed catalog, then
        // record the statement's targets afterwards. Both calls are
        // no-ops outside an explicit transaction.
        let tx_class = crate::classify_stmt_for_tx(&stmt);
        if !matches!(tx_class, crate::TxStmtClass::TxControl) {
            // v7.37.17 (E4 r3) — a unique-key collision found while
            // rebasing fails THIS statement with 40001 (the tx aborts
            // via the standard failed-statement path below, like PG's
            // in-statement 23505 after the lock wait).
            self.maybe_rc_rebase()?;
        }
        // v7.39 (round 552) — what a SERIALIZABLE tx READ, taken before
        // the statement is consumed, recorded after it succeeds.
        let read_tables = crate::transaction::read_tables_of(&stmt);
        // v7.40.12 — taken before the statement is consumed; see
        // `takes_a_snapshot` for the measured list and why the counter
        // needs it.
        let takes_snapshot = crate::transaction::takes_a_snapshot(&stmt);
        // v7.40.12 — a `SERIALIZABLE READ ONLY DEFERRABLE` transaction
        // waits for a snapshot it can run against safely, and this is
        // the moment it would take one. The wait itself cannot happen
        // here: the engine lock is held, and the transaction it is
        // waiting for needs that lock to COMMIT. Report and let the host
        // retry after the guard drops, the same shape row locks use.
        if takes_snapshot
            && let Some(tx_id) = self.current_tx
            && self.deferrable_must_wait(tx_id)
        {
            return Err(EngineError::DeferrableWouldBlock);
        }
        // 9.0.3 — a statement is all-or-nothing, in autocommit too.
        //
        // A statement that failed AFTER writing left what it had written.
        // Measured on the published 9.0.3 against PostgreSQL 18.6, with an
        // AFTER trigger that raises on the second row:
        //
        //   INSERT INTO t VALUES (1, 10), (2, 20)   SPG: both rows stay
        //                                           PG:  no row
        //   UPDATE t SET v = v + 1                  SPG: every row changed
        //                                           PG:  none
        //
        // And the halves disagreed with the log: a failed statement's redo
        // is discarded, so the rows a running server showed were not in the
        // WAL and vanished on restart.
        //
        // Inside an explicit transaction the failure aborts the block and
        // its ROLLBACK undoes the writes, which is PostgreSQL's rule and was
        // already SPG's. This is the autocommit half of the same rule: the
        // catalog before the statement is kept (a clone is structural
        // sharing, which is what BEGIN already relies on) and put back if
        // the statement returns an error.
        // 9.2.0 (N1) — a write that only stamps rows is taken back by its
        // version (`undo_version_in_world`), not by a copy of the whole
        // database from before it: the copy shared every table with the
        // statement, so each write path-copied what it could have changed
        // in place, and the superseded nodes were freed after it.
        let mut stmt = stmt;
        let stamp_undo = self.mvcc_inplace
            && !self.current_tx.is_some_and(|tx| self.is_tx_open(tx))
            && self.writes_only_stamped_rows_with(
                facts.get_or_insert_with(|| self.section_facts(&mut stmt)),
            );
        // A statement in a read section cannot write the committed
        // database, so there is nothing to take back — and putting the copy
        // back would itself be the write. Which statements run there is
        // `runs_in_a_read_section_with`, not `is_readonly`: `SET ROLE` and
        // `SET SESSION AUTHORIZATION` naming a missing role are the first
        // and not the second, and their error aborted the server.
        let undo = (!stamp_undo
            && !self.world.is_shared()
            && !self.current_tx.is_some_and(|tx| self.is_tx_open(tx))
            && !stmt.is_readonly()
            && !matches!(
                stmt,
                Statement::Begin { .. }
                    | Statement::Commit
                    | Statement::Rollback
                    | Statement::Savepoint(_)
                    | Statement::ReleaseSavepoint(_)
                    | Statement::RollbackToSavepoint(_)
                    // 9.2.0 — a setting is session state, never the
                    // catalog; the clone was 1.9% of a transaction that
                    // opens with `SET synchronous_commit = off`.
                    | Statement::SetParameter { .. }
                    | Statement::SetParameterList(_)
                    | Statement::ResetParameter(_)
            ))
        .then(|| self.world.catalog.clone());
        // 9.2.0 — the locking clauses inside subqueries; see
        // `lock_nested_subqueries`. Inside the statement, so a NOWAIT
        // refusal or a lock wait is this statement's outcome like the top
        // level's.
        let result = match self.lock_nested_subqueries(&mut stmt, cancel) {
            Ok(()) => self.dispatch_stmt_inner(stmt, cancel),
            Err(e) => Err(e),
        };
        self.lock_skip_rows = None;
        if result.is_err()
            && let Some(before) = undo
        {
            let discarded = core::mem::replace(&mut self.world.catalog, before);
            // PostgreSQL hands no sequence value out twice, whatever
            // became of the statement that drew it.
            self.world.catalog.carry_counters_from(&discarded);
            if let Some(v) = self.stmt_writer_version {
                self.abort_writer_version(v);
            }
        } else if result.is_err()
            && stamp_undo
            && let Some(v) = self.stmt_writer_version
        {
            self.undo_version_in_world(v);
            self.abort_writer_version(v);
        } else if result.is_ok() {
            // What the host needs if the statement's log record cannot be
            // written or made durable: the same undo, handed over.
            self.statement_undo = match (stamp_undo, self.stmt_writer_version, undo) {
                (true, Some(v), _) => Some(crate::StatementUndo::Version(v)),
                (false, _, Some(before)) => Some(crate::StatementUndo::Catalog(
                    alloc::boxed::Box::new(before),
                )),
                _ => None,
            };
        }
        // 9.0.3 — an autocommit statement's row locks end with it, as its
        // implicit transaction does in PostgreSQL. Only the UPDATE and
        // DELETE paths released them, so `SELECT … FOR UPDATE` outside a
        // transaction left the row locked and the SAME connection's next
        // statement waited for a lock nobody would release:
        //
        //   SELECT id FROM t WHERE id = 1 FOR UPDATE;   1
        //   UPDATE t SET v = v + 1 WHERE id = 1;        canceling statement
        //                                               due to statement timeout
        //
        // PostgreSQL 18.6 answers `UPDATE 1`.
        self.release_autocommit_stmt_locks();
        if result.is_ok() {
            self.record_tx_stmt(&tx_class, takes_snapshot);
            self.record_tx_reads(read_tables);
        }
        // v7.39 (round 298) — the witness is THIS connection's slot.
        // `in_transaction()` is true whenever ANY connection holds a
        // transaction, so an autocommit failure used to abort a block
        // that belonged to somebody else.
        let mine_open = self.current_tx.is_some_and(|tx| self.is_tx_open(tx));
        if !mine_open {
            // The tx ended (COMMIT / ROLLBACK) or we were in autocommit;
            // either way there is no aborted block to remember.
            self.set_current_tx_aborted(false);
        } else if result.is_ok() && is_rollback_to_savepoint {
            // Rolling back to a savepoint recovers the transaction.
            self.set_current_tx_aborted(false);
        } else if matches!(result, Err(EngineError::LockWouldBlock)) {
            // v7.39 (round 300) — NOT a failure: the server drops the
            // engine lock and retries. Marking the block aborted here
            // made the FIRST block poison the transaction, so the
            // retry hit the abort firewall and the waiter lost a
            // deadlock it should have won.
        } else if matches!(
            result,
            Err(EngineError::NeedsRowSection(_) | EngineError::NeedsWriteSection)
        ) {
            // 9.2.0 (L1) — nor this: a write worked out next to readers
            // that must be made in a row section after all wrote nothing,
            // and runs again there; (N4c) nor a COMMIT that must fail
            // alone.
        } else if result.is_err() {
            match statement_image {
                // MySQL rolls the whole transaction back on a deadlock;
                // the host does that in a write section (a ROLLBACK writes
                // the committed catalog), so the block stays aborted here.
                Some(image) if !matches!(result, Err(EngineError::LockDeadlock)) => {
                    self.restore_statement_image(image);
                }
                // A failure inside an open transaction aborts the whole block.
                _ => self.set_current_tx_aborted(true),
            }
        }
        result
    }

    /// What a MySQL statement inside a transaction started from, so its
    /// failure can undo it alone; `None` for any other statement.
    fn mysql_statement_image(
        &self,
        stmt: &Statement,
    ) -> Option<crate::transaction::StatementImage> {
        if !self.sess().speaks_mysql
            || matches!(
                crate::classify_stmt_for_tx(stmt),
                crate::TxStmtClass::TxControl
            )
        {
            return None;
        }
        let st = self.tx_catalogs.get(&self.own_open_tx()?)?;
        Some(crate::transaction::StatementImage {
            catalog: st.catalog.clone(),
            users: st.users.clone(),
        })
    }

    /// v7.38.18 (C12) — the one gate MySQL's diagnostics area passes
    /// through. Every statement runs inside this; the body below is the
    /// dispatch itself.
    pub(crate) fn dispatch_stmt_inner(
        &mut self,
        stmt: Statement,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        // v7.38.18 (C12) — MySQL's diagnostics area belongs to ONE
        // statement, and a read returns the PREVIOUS statement's.
        // Measured on MySQL 9, after an INSERT that bends two values:
        //
        //   SELECT @@warning_count      -> 2   (the INSERT's)
        //   SELECT @@warning_count      -> 0   (the first SELECT's own)
        //   SHOW COUNT(*) WARNINGS      -> unchanged; reads do not publish
        //
        // So the visible set is replaced when a statement ENDS, not
        // when it starts — clearing on entry would make the first read
        // answer 0 and lose the warning entirely. Readers publish
        // nothing, which is why two reads in a row agree.
        //
        // Without any of this the warnings never expire, and a client
        // that checks after the wrong statement is told its data was
        // bent when it was not — worse than silence, because it is a
        // claim. I shipped exactly that a few hours ago; it took
        // writing `SHOW COUNT(*) WARNINGS` to notice.
        //
        // Same place as the NOTICE clear below, and for the same
        // reason: the one point the simple-query and prepared paths
        // both pass through.
        let publishes_warnings = !matches!(&stmt, Statement::ShowParameter(n)
            if n.eq_ignore_ascii_case("warnings")
                || n.eq_ignore_ascii_case("count(*) warnings"));
        if publishes_warnings {
            self.sess_mut().mysql_stmt_warnings.clear();
        }
        let result = self.dispatch_stmt_body(stmt, cancel);
        if publishes_warnings {
            self.sess_mut().mysql_warnings =
                core::mem::take(&mut self.sess_mut().mysql_stmt_warnings);
        }
        result
    }

    fn dispatch_stmt_body(
        &mut self,
        stmt: Statement,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        cancel.check()?;
        // v7.39 — a read-only transaction refuses writes. SPG enforced
        // nothing: `BEGIN READ ONLY; INSERT …` answered `INSERT 0 1` and
        // committed, and `default_transaction_read_only = on` changed
        // nothing either, though both GUCs were in the inventory and both
        // read back the value they were given. Applications open
        // read-only transactions as a SAFETY measure — a reporting
        // connection, a read-only leg in a pool, a "this path must not
        // write" discipline — so accepting the writes is the worst
        // available answer.
        //
        // Here because this is the one point the simple-query and the
        // prepared paths both pass through (see the note above on the
        // warning-area clear, which is here for the same reason).
        // `EXECUTE` and `DO` reach it again for their inner statement,
        // which is how PG gets `DO $$ … INSERT … $$` to fail with
        // `cannot execute INSERT` rather than something about DO.
        if self.sess().current_tx_read_only
            && self
                .current_tx
                .is_some_and(|id| self.tx_catalogs.contains_key(&id))
            && let Some(tag) = stmt.read_only_violation_tag()
        {
            return Err(EngineError::Unsupported(alloc::format!(
                "cannot execute {tag} in a read-only transaction"
            )));
        }
        // v7.17.0 Phase 1.1 — pre-resolve nextval / currval /
        // setval calls in the statement tree. Walks SELECT
        // projection, INSERT VALUES, UPDATE SET, DELETE WHERE,
        // and DEFAULT exprs; replaces sequence FunctionCall
        // nodes with concrete Literal values minted against the
        // catalog. This is the only place that mutates sequence
        // state from a SELECT-shaped path (exec_select_cancel is
        // `&self` and can't reach the catalog mutably).
        //
        // Fast-path: when no sequences exist anywhere in the
        // catalog (the typical hot-path INSERT load), skip the
        // walker entirely. Single map-emptiness check on the
        // catalog beats walking every expression on every call.
        let mut stmt = stmt;
        // v7.17 dump-compat — the fast-path check
        // `sequences().is_empty()` skips pre-resolve when no
        // sequence exists in the *currently active* catalog
        // snapshot. The committed catalog or the implicit-TX
        // catalog may legitimately disagree on this between
        // CREATE SEQUENCE and a later setval(): always run the
        // resolver — the walk is O(expr-count) and dwarfed by
        // the parse cost we just paid.
        self.pre_resolve_sequence_calls_in_statement(&mut stmt)?;
        // v7.39 (round 305, V23) — evaluate any non-constant LIMIT /
        // OFFSET down to a literal row count. It belongs here, at the
        // one point both the simple-query and the prepared path pass
        // through, because every executor reads the row count as
        // `Option<u32>` and takes `None` for "no limit": an expression
        // that reached execution would silently widen the result to the
        // whole table rather than fail.
        self.resolve_limit_exprs_in_statement(&mut stmt, cancel)?;
        // v7.39 (read01 round 57) — the table-privilege gate. A superuser
        // session (the default login, or `SET ROLE admin`) skips it entirely,
        // so nothing changes for a customer who never assumes another role.
        self.acl_check_statement(&stmt)?;
        // v7.39 (round 435) — MySQL commits an open transaction BEFORE it
        // runs DDL (and before a nested START TRANSACTION), where PG keeps
        // the DDL inside the transaction. A MySQL client that writes rows,
        // runs DDL and then rolls back keeps those rows on MySQL and lost
        // them on SPG — silently, since nothing errors. This is the one
        // point every path (simple query, prepared, extended) passes
        // through, so the commit cannot be skipped by a spelling.
        //
        // v7.39 (round 444) — the witness is THIS connection's slot, not
        // `in_transaction()`. That predicate is true whenever ANY connection
        // holds a transaction, so a second client's `BEGIN` tried to commit a
        // slot of its own that held nothing and answered an error instead —
        // caught by `two_mysql_connections_can_each_hold_a_transaction`, which
        // had been failing since round 435 introduced this hook. Same
        // global-vs-slot confusion rounds 279 / 283 / 298 / 304 each fixed
        // elsewhere; `current_tx` is the connection's own slot here, set by
        // `execute_in_with_cancel` before dispatch.
        let in_own_tx = self.current_tx.is_some_and(|t| self.is_tx_open(t));
        if self.sess().speaks_mysql && in_own_tx && stmt.mysql_implicit_commit() {
            self.exec_commit()?;
        }
        let result = match stmt {
            // v7.39 (round 547) — `ALTER ROLE … SET/RESET` and
            // `ALTER DATABASE … SET/RESET`. These reported success and
            // changed nothing: both fell into the parser's pg_dump
            // no-op tail, so a DBA setting a per-role default got no
            // effect and no error.
            Statement::SetDbRoleSetting(st) => {
                // PG refuses a scope that names something absent.
                // v7.39 (round 696) — one predicate. This wrote its own
                // (`users.any(…) || postgres`), `acl_check_role_exists`
                // wrote a third, and round 652 already recorded what
                // happens when a role predicate and the catalog it reflects
                // disagree. `role_exists` is the one that answers.
                if let Some(role) = &st.role
                    && !self.role_exists(role)
                {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "role \"{role}\" does not exist"
                    )));
                }
                if let Some(db) = &st.database {
                    let current = self
                        .sess()
                        .session_params
                        .get("spg.database")
                        .cloned()
                        .unwrap_or_else(|| alloc::string::String::from("spg"));
                    if !db.eq_ignore_ascii_case(&current) {
                        return Err(EngineError::Unsupported(alloc::format!(
                            "database \"{db}\" does not exist"
                        )));
                    }
                }
                self.check_alter_role_setting(st.role.as_deref(), st.database.as_deref())?;
                let db = st.database.clone().unwrap_or_default();
                let role = st.role.clone().unwrap_or_default();
                let cat = self.active_catalog_mut();
                match (&st.param, &st.value) {
                    (None, _) => cat.reset_db_role_settings(&db, &role),
                    (Some(p), v) => cat.set_db_role_setting(&db, &role, p, v.as_deref()),
                }
                Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: true,
                })
            }
            // v7.39 (round 430) — MySQL USER variables. The value is an
            // arbitrary expression, evaluated against an empty row (a
            // user-variable assignment is a statement, not a per-row thing),
            // and stored in the session's own namespace.
            //
            // Every right-hand side sees the state as it was BEFORE the
            // statement — the assignments do NOT become visible to each
            // other. Measured on MariaDB 11: with both fresh,
            // `SET @p = 1, @q = @p + 1` leaves @q NULL; with @r already 100,
            // `SET @r = 1, @s = @r + 1` leaves @s at 101, i.e. @r's OLD
            // value. (Separate statements do chain, as you would expect.)
            // So: evaluate them all, THEN apply them all.
            Statement::SetUserVars(assigns, settings) => {
                let mut resolved: Vec<(String, spg_storage::Value<'static>)> =
                    Vec::with_capacity(assigns.len());
                for (name, mut expr) in assigns {
                    // `SET @total = (SELECT SUM(v) FROM t)` is ordinary MySQL,
                    // so the scalar subqueries have to be materialised the way
                    // every other statement's do — eval_expr itself refuses to
                    // meet one.
                    self.resolve_expr_subqueries(&mut expr, cancel)?;
                    let cols: Vec<ColumnSchema> = Vec::new();
                    let value = {
                        let ctx = self.ev_ctx(&cols, None);
                        let empty = spg_storage::Row::new(Vec::new());
                        crate::eval::eval_expr(&expr, &empty, &ctx).map_err(EngineError::Eval)?
                    };
                    resolved.push((name, value.into_owned()));
                }
                for (name, value) in resolved {
                    self.sess_mut().user_vars.insert(name, value);
                }
                // v7.39 (round 554) — the session settings written in
                // the same statement, applied after the saves. Routed
                // through the ordinary SET path so `SQL_MODE` still
                // flips strictness and the rest land where a plain
                // `SET x = y` puts them.
                for (name, value) in settings {
                    let rendered = match crate::conversions::literal_expr_to_value_in(
                        value.clone(),
                        Some(self.active_catalog()),
                    ) {
                        Ok(v) => crate::eval::value_to_text(&v),
                        Err(_) => alloc::format!("{value}"),
                    };
                    let _ = self.execute(&alloc::format!("SET {name} = '{rendered}'"));
                }
                Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: false,
                })
            }
            // v7.39 (round 277) — SQL-level prepared statements.
            Statement::Prepare {
                name,
                param_types,
                body,
                source,
            } => self.exec_prepare(name, param_types, *body, source),
            Statement::Execute { name, args } => self.exec_execute(&name, &args, cancel),
            Statement::Deallocate(name) => self.exec_deallocate(name.as_deref()),
            // v7.39 (round 278) — both were accepted and dropped. They
            // are reported as MISSING OBJECTS rather than as syntax
            // errors, because the SQL parses fine; what is absent is a
            // procedure catalog and a prepared-transaction registry.
            // v7.39 (round 280) — extended statistics as a real
            // catalog object. The planner does not consult them yet;
            // recording them is what makes a pg_dump restore and
            // reflection honest, instead of the statement vanishing.
            Statement::CreateStatistics {
                name,
                if_not_exists,
                kinds,
                columns,
                table,
            } => self.exec_create_statistics(name, if_not_exists, kinds, columns, table),
            Statement::DropStatistics { name, if_exists } => {
                self.exec_drop_statistics(&name, if_exists)
            }
            Statement::Call(name) => Err(EngineError::Unsupported(alloc::format!(
                "procedure {name}() does not exist HINT: No procedure matches the given name \
                 and argument types. You might need to add explicit type casts."
            ))),
            Statement::PrepareTransaction(_) => Err(EngineError::Unsupported(String::from(
                "prepared transactions are disabled HINT: Set \"max_prepared_transactions\" \
                 to a nonzero value.",
            ))),
            Statement::CreateTable(s) => self.exec_create_table(s),
            // v7.39 (round 218) — server-side cursors.
            Statement::DeclareCursor {
                name,
                scroll,
                hold,
                query,
            } => self.exec_declare_cursor(name, scroll, hold, *query),
            Statement::FetchCursor { name, direction } => self.exec_fetch_cursor(&name, direction),
            Statement::MoveCursor { name, direction } => self.exec_move_cursor(&name, direction),
            Statement::CloseCursor { name } => self.exec_close_cursor(name.as_deref()),
            // v7.39 (round 222) — LISTEN/NOTIFY with real delivery.
            Statement::Listen(ch) => self.exec_listen(ch),
            Statement::Notify { channel, payload } => self.exec_notify(channel, payload),
            Statement::Unlisten(ch) => self.exec_unlisten(ch),
            // v7.9.15 — CREATE EXTENSION is a no-op on SPG. Returns
            // CommandOk with affected=0; modified_catalog=false so
            // the WAL doesn't grow a useless entry. mailrs F3.
            Statement::CreateExtension(_) => Ok(QueryResult::CommandOk {
                affected: 0,
                modified_catalog: false,
            }),
            // v7.16.2 — DO $$ ... $$ block. mailrs round-10 A.2
            // — the pre-v7.9.27 no-op SILENTLY swallowed every
            // mailrs migrate-038/-040/-042 idempotent rename
            // (the IF EXISTS … THEN ALTER … END block never
            // ran). v7.16.2 dispatches to exec_do_block which
            // runs the PlPgSqlBlock at top level via the same
            // execute_stmts machinery the trigger executor
            // uses (NEW=None, OLD=None — DO blocks have no
            // row context).
            Statement::DoBlock(body) => self.exec_do_block(body),
            // v7.14.0 — empty-statement no-op for pg_dump /
            // mysqldump preamble lines that collapse to nothing
            // after comment-stripping.
            Statement::Empty => Ok(QueryResult::CommandOk {
                affected: 0,
                modified_catalog: false,
            }),
            // v7.39 (round 695) — `ALTER SYSTEM SET|RESET <name>`. SPG has
            // no postgresql.auto.conf to write, so nothing is APPLIED; what
            // changed is that a name PG18 does not know is now refused
            // instead of accepted. It reuses the session's own GUC check —
            // one place decides what a parameter name means, so `SET` and
            // `ALTER SYSTEM` cannot drift apart in what they accept.
            //
            // The F31 audit found this: the test was called
            // `alter_system_set_no_op` and set `work_mem`, a name that
            // exists, so it could never have caught a name that does not.
            // v7.39 (round 696) — the four statements the F31 sweep found
            // accepting a name that does not exist. SPG still performs
            // nothing for any of them; what changed is that it no longer
            // says "understood" about an object that is not there.
            // v7.39 (round 707) — see Statement::DropAggregate. Existence
            // first across the whole list (PG's order, measured), canonical
            // type names in the signature, and every SPG aggregate is a
            // built-in, so a name that exists is undroppable.
            Statement::DropAggregate { if_exists, items } => {
                let render = |name: &str, args: &Option<Vec<String>>| -> alloc::string::String {
                    match args {
                        None => alloc::format!("{name}(*)"),
                        Some(a) => {
                            let canon: Vec<alloc::string::String> = a
                                .iter()
                                .map(|t| {
                                    crate::conversions::type_name_to_data_type(t).map_or_else(
                                        || t.clone(),
                                        crate::conversions::pg_type_name_for_error,
                                    )
                                })
                                .collect();
                            alloc::format!("{name}({})", canon.join(", "))
                        }
                    }
                };
                for (name, args) in &items {
                    if !crate::aggregate::is_aggregate_name(name.as_str()) {
                        if if_exists {
                            continue;
                        }
                        return Err(EngineError::Unsupported(alloc::format!(
                            "aggregate {} does not exist",
                            render(name, args)
                        )));
                    }
                }
                if let Some((name, args)) = items
                    .iter()
                    .find(|(n, _)| crate::aggregate::is_aggregate_name(n.as_str()))
                {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "cannot drop function {} because it is required by the database system",
                        render(name, args)
                    )));
                }
                Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: false,
                })
            }
            // v7.39 (round 750) — `ALTER ROLE … PASSWORD` really rotates
            // the credential now (it was a recorded no-op — ledgered as a
            // security defect in round 710: `ALTER USER x PASSWORD 'new'`
            // answered ALTER ROLE and the OLD password kept working).
            Statement::AlterRolePassword { name, password } => {
                if !self.role_exists(name.as_str()) {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "role \"{name}\" does not exist"
                    )));
                }
                self.check_alter_role_password(&name)?;
                self.alter_user_password(&name, password.as_deref())
                    .map_err(|e| EngineError::Unsupported(alloc::format!("ALTER ROLE: {e}")))?;
                Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: self.catalog_change_is_committed(),
                })
            }
            // 9.0.0 — `ALTER {SEQUENCE|VIEW|MATERIALIZED VIEW|TYPE|
            // DOMAIN|FUNCTION} … OWNER TO <role>`. `ALTER TABLE` recorded
            // the owner and these five did not, so a dump re-created them
            // owned by whoever ran the restore.
            Statement::AlterObjectOwner { kind, name, role } => {
                let role = self.role_named_by(&role);
                self.exec_alter_object_owner(kind, &name, &role)?;
                Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: self.catalog_change_is_committed(),
                })
            }
            // 9.0.0 — `ALTER {VIEW|MATERIALIZED VIEW|TYPE} … RENAME TO`,
            // which reported success and kept the old name.
            Statement::AlterObjectRename {
                kind,
                name,
                new_name,
            } => {
                self.exec_alter_object_rename(kind, &name, &new_name)?;
                Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: self.catalog_change_is_committed(),
                })
            }
            Statement::LockTable {
                names,
                mode,
                nowait,
            } => self.exec_lock_table(&names, mode, nowait),
            Statement::ValidateOnly { kind, names } => {
                use spg_sql::ast::ValidateOnlyKind as K;
                match kind {
                    K::SessionAuthorization => {
                        for n in names {
                            self.check_role_setting_names_a_role(&n)?;
                        }
                    }
                    K::RoleName => {
                        for n in names {
                            if !self.role_exists(n.as_str()) {
                                return Err(EngineError::Unsupported(alloc::format!(
                                    "role \"{n}\" does not exist"
                                )));
                            }
                        }
                    }
                    // PG18 refuses this whatever it names, because no label
                    // provider is loaded — and SPG has none either, so the
                    // refusal is the honest answer rather than a stand-in.
                    // v7.39 (round 697) — one list answers both, which is
                    // why these and `pg_extension` cannot disagree.
                    //
                    // A WARNING, not an error, and that is a deliberate
                    // departure from PG. PG can error because an extension
                    // can be installed there; SPG cannot be installed into,
                    // so refusing would turn a customer dump that restores
                    // today into one that needs editing. Saying nothing was
                    // the actual defect: `CREATE EXTENSION hstore` reported
                    // success and nothing hstore-shaped worked afterwards.
                    // 8.0.3 — and the two now install and remove; see
                    // `extension`.
                    K::ExtensionAvailable => {
                        let modified_catalog = self.exec_create_extension(&names)?;
                        return Ok(QueryResult::CommandOk {
                            affected: 0,
                            modified_catalog,
                        });
                    }
                    K::ExtensionInstalled => {
                        let modified_catalog = self.exec_drop_extension(&names)?;
                        return Ok(QueryResult::CommandOk {
                            affected: 0,
                            modified_catalog,
                        });
                    }
                    // v7.39 (round 708) — ALTER TYPE's no-op forms validate
                    // the name against the three user-type catalogs.
                    K::TypeName => {
                        for n in &names {
                            let cat = self.active_catalog();
                            if !cat.enum_types().contains_key(n)
                                && !cat.domain_types().contains_key(n)
                                && !cat.composite_types().contains_key(n)
                            {
                                return Err(EngineError::Unsupported(alloc::format!(
                                    "type \"{n}\" does not exist"
                                )));
                            }
                        }
                    }
                    // v7.39 (round 708) — names[0] = aggregate, rest = arg
                    // type names; existence by name (round 707's residual on
                    // overloads applies here too).
                    K::AggregateName => {
                        let Some(name) = names.first() else {
                            return Ok(QueryResult::CommandOk {
                                affected: 0,
                                modified_catalog: false,
                            });
                        };
                        if !crate::aggregate::is_aggregate_name(name.as_str()) {
                            let canon: Vec<alloc::string::String> = names[1..]
                                .iter()
                                .map(|t| {
                                    if t == "*" {
                                        alloc::string::String::from("*")
                                    } else {
                                        crate::conversions::type_name_to_data_type(t).map_or_else(
                                            || t.clone(),
                                            crate::conversions::pg_type_name_for_error,
                                        )
                                    }
                                })
                                .collect();
                            return Err(EngineError::Unsupported(alloc::format!(
                                "aggregate {name}({}) does not exist",
                                canon.join(", ")
                            )));
                        }
                    }
                    // v7.39 (round 708) — SPG ships no conversions at all,
                    // so PG's not-found answer is total here.
                    K::ConversionName => {
                        if let Some(n) = names.first() {
                            return Err(EngineError::Unsupported(alloc::format!(
                                "conversion \"{n}\" does not exist"
                            )));
                        }
                    }
                    // v7.39 (round 708) — the shipped languages are
                    // required; anything else does not exist. Both wordings
                    // are PG18 measurements.
                    K::LanguageName => {
                        // One name per statement; PG errors on the first
                        // either way, so `first` says what the loop only
                        // implied (clippy: never actually loops).
                        if let Some(n) = names.first() {
                            let lc = n.to_ascii_lowercase();
                            return Err(EngineError::Unsupported(match lc.as_str() {
                                "plpgsql" => alloc::format!(
                                    "cannot drop language {lc} because extension {lc} requires it"
                                ),
                                "sql" | "internal" | "c" => alloc::format!(
                                    "cannot drop language {lc} because it is required by the database system"
                                ),
                                _ => alloc::format!("language \"{n}\" does not exist"),
                            }));
                        }
                    }
                    // v7.39 (round 709) — batch-2 name checks, each wording
                    // a PG18 measurement.
                    K::CollationName => {
                        for n in &names {
                            if !crate::collate::is_supported(n) {
                                return Err(EngineError::Unsupported(alloc::format!(
                                    "collation \"{n}\" for encoding \"UTF8\" does not exist"
                                )));
                            }
                        }
                    }
                    K::TsConfigName => {
                        for n in &names {
                            // One list with the pg_ts_config synth: SPG
                            // ships `simple` and `english`.
                            if !n.eq_ignore_ascii_case("simple")
                                && !n.eq_ignore_ascii_case("english")
                            {
                                return Err(EngineError::Unsupported(alloc::format!(
                                    "text search configuration \"{n}\" does not exist"
                                )));
                            }
                        }
                    }
                    K::EventTriggerName => {
                        if let Some(n) = names.first() {
                            return Err(EngineError::Unsupported(alloc::format!(
                                "event trigger \"{n}\" does not exist"
                            )));
                        }
                    }
                    K::TablespaceName => {
                        if let Some(n) = names.first() {
                            return Err(EngineError::Unsupported(
                                if n.eq_ignore_ascii_case("pg_default")
                                    || n.eq_ignore_ascii_case("pg_global")
                                {
                                    alloc::format!("permission denied for tablespace {n}")
                                } else {
                                    alloc::format!("tablespace \"{n}\" does not exist")
                                },
                            ));
                        }
                    }
                    K::LargeObjectOid => {
                        if let Some(n) = names.first() {
                            let oid: u32 = n.parse().unwrap_or(0);
                            if !self.active_catalog().large_objects().contains_key(&oid) {
                                return Err(EngineError::Unsupported(alloc::format!(
                                    "large object {n} does not exist"
                                )));
                            }
                        }
                    }
                    // v7.39 (round 706) — see ValidateOnlyKind::ForeignInfra
                    // for why this warns instead of copying PG's refusal.
                    K::ForeignInfra => {
                        self.warning(alloc::string::String::from(
                            "foreign-data infrastructure is not provided by this build; \
                             SPG accepts the statement so a dump restores, but no foreign \
                             server, wrapper or table it defines will function",
                        ));
                    }
                    K::SecurityLabel => {
                        return Err(EngineError::Unsupported(alloc::string::String::from(
                            "no security label providers have been loaded",
                        )));
                    }
                }
                Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: false,
                })
            }
            Statement::DropDatabase { name, if_exists } => {
                // PG refuses this inside a transaction block; so does
                // CREATE DATABASE, and both go through the same guard.
                self.require_no_transaction_block("DROP DATABASE")?;
                let is_current = self
                    .session_param("spg.database")
                    .unwrap_or("spg")
                    .eq_ignore_ascii_case(&name);
                if is_current {
                    return Err(EngineError::Unsupported(alloc::string::String::from(
                        "cannot drop the currently open database",
                    )));
                }
                // 9.0.0 (C8) — a database `CREATE DATABASE` made owns its
                // relations, so dropping it takes them. Before this, the
                // name was the whole of it: the statement could only
                // refuse, because there was nothing to drop.
                if self.active_catalog().created_databases().contains(&name) {
                    let owned = self.relations_in_database(&name);
                    for key in owned {
                        self.drop_relation_key(&key);
                    }
                    self.active_catalog_mut().forget_created_database(&name);
                    return Ok(QueryResult::CommandOk {
                        affected: 0,
                        modified_catalog: self.catalog_change_is_committed(),
                    });
                }
                if if_exists {
                    self.notice(alloc::format!(
                        "database \"{name}\" does not exist, skipping"
                    ));
                    return Ok(QueryResult::CommandOk {
                        affected: 0,
                        modified_catalog: false,
                    });
                }
                Err(EngineError::Unsupported(alloc::format!(
                    "database \"{name}\" does not exist"
                )))
            }
            Statement::NoOpPreventedInTransaction {
                what,
                collation,
                name,
            } => {
                self.require_no_transaction_block(&what)?;
                // v7.38.18 — the NAME is a no-op here; the collation is
                // not. A bootstrap script that says `LC_COLLATE
                // 'de_DE.utf8'` and gets the container's `LANG` instead
                // has a different answer to every ORDER BY it runs, and
                // nothing told it so.
                let mut modified_catalog = false;
                // v7.38.19 — record the name, so `pg_database` can list a
                // database that was just created and can be connected to.
                // sentori reported both halves of this against 7.38.18:
                // `dd` answered `current_database()` and was absent from
                // the catalogue, which is what `psql \l`, a migration
                // tool's "does this database exist", and a backup script
                // that enumerates all read.
                if let Some(n) = &name
                    && self.active_catalog_mut().record_created_database(n)
                {
                    modified_catalog = true;
                }
                if let Some(c) = collation {
                    if self.declare_database_collation(&c)? {
                        modified_catalog = true;
                        // v7.38.19 — and say so. SPG serves ONE database
                        // and answers to any name, so a collation asked
                        // for by any name is server-wide; under
                        // PostgreSQL's model nothing a CREATE DATABASE
                        // does can reach an existing database, and
                        // sentori watched a statement naming `dd` change
                        // how `d` compares text. The behaviour is what
                        // being single-database means and cannot be
                        // fixed without a second database; being silent
                        // about it can be.
                        // 9.0.0 (C8) — a database made here owns its
                        // relations, but the COLLATION is still one
                        // setting for the whole datadir: index keys are
                        // built under it, and they are not per database.
                        self.warning(alloc::format!(
                            "SPG stores one collation per datadir, so {c:?} now \
                             applies to every database it holds. PostgreSQL \
                             keeps one per database"
                        ));
                    } else {
                        self.warning(alloc::format!(
                            "collation {c:?} was not applied: this database \
                             already has tables, and their index keys were \
                             built under {:?}",
                            self.world.catalog.db_collation()
                        ));
                    }
                }
                Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog,
                })
            }
            Statement::AlterSystem { parameter } => {
                // PG refuses this inside a transaction block (25001): it
                // edits postgresql.auto.conf, which no rollback undoes.
                self.require_no_transaction_block("ALTER SYSTEM")?;
                if let Some(name) = parameter
                    && let Some(msg) = self.reject_unsettable_guc(name.as_str())
                {
                    return Err(EngineError::Unsupported(msg));
                }
                Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: false,
                })
            }
            Statement::DropTable {
                names,
                if_exists,
                cascade,
            } => self.exec_drop_table(names, if_exists, cascade),
            Statement::DropIndex {
                name,
                if_exists,
                table,
            } => self.exec_drop_index(name, if_exists, table),
            Statement::CreateIndex(s) => {
                // PG bars only the CONCURRENTLY form inside a transaction
                // block (25001); a plain CREATE INDEX there is fine.
                if s.concurrently {
                    self.require_no_transaction_block("CREATE INDEX CONCURRENTLY")?;
                }
                self.exec_create_index(s)
            }
            Statement::Insert(mut s) => {
                self.validate_insert(&s, self.active_catalog())?;
                // v7.39.13 — resolve scalar subqueries before the row
                // walk, which UPDATE has done since embed round-12 and
                // DELETE since round 157. INSERT never did, so
                // `INSERT INTO d (n) VALUES ((SELECT max(n) FROM s))`
                // reached row eval with the subquery still in the tree
                // and raised "subquery reached row eval — engine
                // resolver bug", for every type. PG 18.6 accepts all of
                // them. Reported by sentori against 7.39.12; it is not a
                // regression, it is a path the ORDER BY fix of that
                // version did not reach.
                //
                // Not with a WITH clause, for the reason the UPDATE arm
                // gives: the CTE temps are not installed yet, so a
                // subquery reading one would miss it or — worse — read a
                // same-named real table instead.
                if s.ctes.is_empty() {
                    for row in &mut s.rows {
                        for e in row.iter_mut() {
                            self.resolve_expr_subqueries(e, cancel)?;
                        }
                    }
                    if let Some(clause) = &mut s.on_conflict
                        && let spg_sql::ast::OnConflictAction::Update {
                            assignments,
                            where_,
                        } = &mut clause.action
                    {
                        for (_, e) in assignments.iter_mut() {
                            self.resolve_expr_subqueries(e, cancel)?;
                        }
                        if let Some(w) = where_ {
                            self.resolve_expr_subqueries(w, cancel)?;
                        }
                    }
                }
                // v7.39 (pg_stat knife A) — per-table n_tup_ins. Charged
                // to the statement's target (a partition-routed insert
                // charges the parent; ON CONFLICT updates count here
                // too — split is a recorded residual).
                let stat_table = s.table.clone();
                let r = self.exec_insert(s)?;
                if let QueryResult::CommandOk { affected, .. } = &r {
                    self.shared
                        .stat_tup_inserted
                        .fetch_add(*affected as u64, core::sync::atomic::Ordering::Relaxed);
                    // r192 — engine-side, non-transactional (see
                    // table_write_stats): in-tx bumps used to land on
                    // the shadow table and vanish in the RC rebase.
                    self.note_table_write(&stat_table, *affected as u64, 0, 0);
                }
                Ok(r)
            }
            Statement::Update(mut s) => {
                self.validate_update(&s, self.active_catalog())?;
                // Materialise uncorrelated subqueries in SET / WHERE
                // before the row walk — the SELECT path has done this
                // since v4.10; UPDATE gained it for mailrs's
                // `UPDATE … WHERE id IN (SELECT … FOR UPDATE SKIP
                // LOCKED)` claim pattern (embed round-12).
                // v7.39 (round 157) — NOT with a WITH clause: the CTE
                // temps aren't installed yet here, so a subquery reading
                // a CTE either failed ("relation does not exist") or —
                // when a same-named real table existed — silently read
                // THAT. exec_update_with_ctes resolves after the temps
                // install instead.
                if s.ctes.is_empty() {
                    for (_, e) in &mut s.assignments {
                        self.resolve_expr_subqueries(e, cancel)?;
                    }
                    if let Some(w) = &mut s.where_ {
                        self.resolve_expr_subqueries(w, cancel)?;
                    }
                }
                let r = self.exec_update_cancel(&s, cancel)?;
                if let QueryResult::CommandOk { affected, .. } = &r {
                    self.shared
                        .stat_tup_updated
                        .fetch_add(*affected as u64, core::sync::atomic::Ordering::Relaxed);
                    self.note_table_write(&s.table, 0, *affected as u64, 0);
                }
                Ok(r)
            }
            Statement::Delete(mut s) => {
                self.validate_delete(&s, self.active_catalog())?;
                // v7.39 (round 157) — see the Update arm: with a WITH
                // clause the resolve runs after the CTE temps install.
                if s.ctes.is_empty()
                    && let Some(w) = &mut s.where_
                {
                    self.resolve_expr_subqueries(w, cancel)?;
                }
                let r = self.exec_delete_cancel(&s, cancel)?;
                if let QueryResult::CommandOk { affected, .. } = &r {
                    self.shared
                        .stat_tup_deleted
                        .fetch_add(*affected as u64, core::sync::atomic::Ordering::Relaxed);
                    self.note_table_write(&s.table, 0, 0, *affected as u64);
                }
                Ok(r)
            }
            Statement::Merge(s) => self.exec_merge_cancel(&s, cancel),
            // v7.39 (round 295, E3 Phase 1b) — a locking SELECT takes its
            // locks in a `&mut self` pre-pass that respects LIMIT, then
            // runs the ordinary read path with the rows another
            // transaction holds excluded.
            Statement::Select(ref sel) if sel.locking.is_some() => {
                let sel = sel.clone();
                self.lock_skip_rows = None;
                let pre = self.run_locking_prepass(&sel);
                if let Err(e) = pre {
                    self.lock_skip_rows = None;
                    return Err(e);
                }
                let out = self.exec_select_cancel(&sel, cancel);
                self.lock_skip_rows = None;
                out
            }
            Statement::Select(s) => {
                // v7.38 (read01 P3.20) — `SELECT set_config(name, value,
                // is_local)` is the writing sibling of SHOW / current_setting;
                // apply it to the session store (respecting is_local) so the
                // four GUC surfaces stay unified. pg_dump's
                // `SELECT set_config('search_path', '', false)` relies on this.
                if let Some(r) = self.try_exec_set_config(&s)? {
                    return Ok(r);
                }
                if s.ctes.iter().any(|c| c.body.is_modifying()) {
                    self.exec_select_with_modifying_ctes(s, cancel)
                } else {
                    self.exec_select_cancel(&s, cancel)
                }
            }
            // v7.39 (round 249) — the engine is no_std: the HOST reads the
            // file and calls `copy_from_buffer`. Reaching this arm means a
            // host that hasn't wired the file endpoint.
            Statement::CopyFromFile { path, .. } => Err(EngineError::Unsupported(alloc::format!(
                "COPY FROM file: the host must read {path:?} and call copy_from_buffer"
            ))),
            // 9.0.3 — the rows arrive out of band; the host streams them
            // through `copy_target` / `copy_row`.
            Statement::CopyFromStdin { .. } => Err(EngineError::Unsupported(
                "COPY FROM STDIN: the host must stream the rows".into(),
            )),
            Statement::CopyTo {
                table,
                table_qualified,
                columns,
                query,
                options,
            } => self.exec_copy_to(
                &table,
                table_qualified,
                columns.as_deref(),
                query.as_deref(),
                &options,
                cancel,
            ),
            // v7.39 (round 252) — the engine is no_std: the HOST renders
            // via `copy_to_buffer` and writes the file itself.
            Statement::CopyToFile { path, .. } => Err(EngineError::Unsupported(alloc::format!(
                "COPY TO file: the host must render via copy_to_buffer and write {path:?}"
            ))),
            // v7.39 (round 475) — a redundant BEGIN inside a transaction.
            //
            // SPG raised "a transaction is already open" AND left the
            // transaction in the aborted state, so the next statement failed
            // with "current transaction is aborted" and the whole block was
            // lost. A connection pooler or a framework that wraps its own
            // BEGIN around one the caller already opened does this routinely.
            //
            // The two oracles genuinely differ, and both were measured:
            //   PG18       WARNING: there is already a transaction in
            //              progress — the BEGIN is a no-op and the existing
            //              transaction continues (a later ROLLBACK undoes
            //              everything, both rows in the probe).
            //   MariaDB 11 START TRANSACTION implicitly COMMITS the open one
            //              and begins a new one (the first row survives the
            //              rollback, the second does not).
            // The predicate is THIS connection's slot, not the engine-global
            // `in_transaction()`: the server shares one Engine, so the global
            // form makes connection B's BEGIN see connection A's transaction
            // (rounds 279 / 283 / 298 / 304 / 443 / 444 are the same trap).
            Statement::Begin(modes)
                if self.current_tx.is_some_and(|t| self.is_tx_open(t))
                    && !self.sess_mut().speaks_mysql =>
            {
                // v7.40.12 — the BEGIN is a no-op for the transaction's
                // ROWS, which is what the measurement above established;
                // it is NOT a no-op for its MODES, which this dropped.
                // Measured on PG 18.6, one statement per round trip:
                //
                //   BEGIN; SELECT 1;
                //   SHOW transaction_read_only        -> off
                //   BEGIN READ ONLY                   -> WARNING …
                //   SHOW transaction_read_only        -> on
                //
                // and the refusals come with it: `SELECT 1; BEGIN
                // ISOLATION LEVEL SERIALIZABLE` reports `SET TRANSACTION
                // ISOLATION LEVEL must be called before any query` —
                // PG's words for a statement the user spelled `BEGIN`.
                //
                // The pgwire multi-statement path wraps every script in
                // a transaction, so EVERY leading `BEGIN` in a script is
                // a nested one: dropping the modes there made
                // `BEGIN READ ONLY; INSERT …; COMMIT;` sent as one
                // script accept the write and commit it. A read-only
                // transaction is a safety mechanism; accepting the write
                // is the worst available answer.
                //
                // No warning when the open transaction is the host's own
                // implicit script wrap: PG does not warn there either
                // (measured — `SELECT 1; BEGIN READ ONLY; …` is silent,
                // while the same thing inside an explicit block warns).
                if !self.current_tx_is_implicit() {
                    self.warning(alloc::string::String::from(
                        "there is already a transaction in progress",
                    ));
                }
                self.apply_set_transaction(modes)
            }
            Statement::Begin(modes) if self.current_tx.is_some_and(|t| self.is_tx_open(t)) => {
                // MySQL dialect: commit what is open, then start fresh.
                self.exec_commit()?;
                self.exec_begin(modes)
            }
            Statement::Begin(modes) => self.exec_begin(modes),
            // v7.39 (round 435) — a bare COMMIT / ROLLBACK outside a
            // transaction is a no-op that SUCCEEDS. Measured on both
            // oracles: PG18 answers `WARNING: there is no transaction in
            // progress` and still reports COMMIT / ROLLBACK; MariaDB 11
            // succeeds silently. SPG answered "no active transaction" as an
            // ERROR to both dialects — a divergence from each of them.
            // It moved onto the hot path with the implicit-commit rule
            // above, which leaves a client's trailing ROLLBACK with nothing
            // to roll back.
            // 9.2.0 — THIS connection's transaction: asked of any, another
            // connection's open transaction turned a trailing COMMIT into
            // an error ("no active transaction").
            Statement::Commit | Statement::Rollback if self.own_open_tx().is_none() => {
                if !self.sess().speaks_mysql {
                    self.warning(alloc::string::String::from(
                        "there is no transaction in progress",
                    ));
                }
                Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: false,
                })
            }
            Statement::Commit => self.exec_commit(),
            Statement::Rollback => self.exec_rollback(),
            Statement::Savepoint(name) => self.exec_savepoint(name),
            Statement::RollbackToSavepoint(name) => self.exec_rollback_to_savepoint(&name),
            Statement::ReleaseSavepoint(name) => self.exec_release_savepoint(&name),
            Statement::ShowTables => Ok(self.exec_show_tables()),
            Statement::ShowDatabases => Ok(self.exec_show_databases()),
            // v7.39.2 — record the NAME. SPG serves one database and
            // answers to any name, so there is no catalog to switch; what
            // a client can observe is `DATABASE()`, and it answered a
            // constant. The PostgreSQL wire has recorded the same thing
            // in the same place since v7.39.
            Statement::UseDatabase(name) => {
                self.set_session_param(
                    alloc::string::String::from("spg.database"),
                    spg_sql::ast::SetValue::String(name),
                );
                Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: false,
                })
            }
            Statement::ShowCreateTable(name) => self.exec_show_create_table(&name),
            Statement::ShowIndexes(name) => self.exec_show_indexes(&name),
            Statement::ShowStatus => Ok(self.exec_show_status()),
            Statement::ShowVariables => Ok(self.exec_show_variables()),
            Statement::ShowVariablesLike(p) => Ok(self.exec_show_variables_like(&p)),
            Statement::ShowProcesslist => Ok(self.exec_show_processlist()),
            Statement::Kill { query_only, id } => self.exec_kill(query_only, &id),
            Statement::Discard(target) => self.exec_discard(target),
            Statement::ShowColumns(table) => self.exec_show_columns(&table),
            Statement::ShowUsers => Ok(self.exec_show_users()),
            Statement::ShowPublications => Ok(self.exec_show_publications()),
            Statement::ShowSubscriptions => Ok(self.exec_show_subscriptions()),
            Statement::CreateUser(s) => self.exec_create_user(&s),
            Statement::DropUser { names, if_exists } => self.exec_drop_user(&names, if_exists),
            Statement::SetRole(role) => {
                match role {
                    Some(name) => {
                        // v7.39 (read01 round 58) — PG rejects a SET ROLE to a
                        // role that does not exist. Before roles were real
                        // there was nothing to check against, so any name was
                        // accepted — and a typo silently put the session into
                        // a role that held nothing.
                        self.check_role_setting_names_a_role(&name)?;
                        self.check_set_role(&name)?;
                        self.sess_settings_mut().session_params.insert(
                            alloc::string::String::from(crate::session::CURRENT_ROLE_KEY),
                            name,
                        );
                    }
                    None => {
                        self.sess_settings_mut()
                            .session_params
                            .remove(crate::session::CURRENT_ROLE_KEY);
                    }
                }
                Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: false,
                })
            }
            Statement::Grant(g) => self.exec_grant(&g, true),
            Statement::Revoke(g) => self.exec_grant(&g, false),
            Statement::CreatePolicy(s) => self.exec_create_policy(s),
            Statement::AlterPolicy(s) => self.exec_alter_policy(s),
            Statement::DropPolicy(s) => self.exec_drop_policy(s),
            // v7.39 (round 286) — ANALYZE over DML really executes, so it
            // needs the `&mut self` sibling. Everything else (including
            // plain EXPLAIN of a write) stays on the read-only renderer.
            // v7.39 (round 288) — SET CONSTRAINTS sets the timing for the
            // rest of the transaction. IMMEDIATE also runs everything the
            // transaction has postponed, right here — PG raises the
            // violation at this statement, not at COMMIT.
            Statement::SetConstraints { names, deferred } => {
                self.exec_set_constraints(&names, deferred)
            }
            Statement::Explain(e)
                if e.analyze
                    && !e.suggest
                    && matches!(
                        &*e.inner,
                        Statement::Insert(_) | Statement::Update(_) | Statement::Delete(_)
                    ) =>
            {
                self.exec_explain_analyze_dml(&e, cancel)
            }
            Statement::Explain(e) => self.exec_explain(&e, cancel),
            Statement::AlterIndex(s) => self.exec_alter_index(s),
            Statement::AlterTable(s) => self.exec_alter_table(s),
            Statement::CreatePublication(s) => self.exec_create_publication(s),
            Statement::DropPublication { name, if_exists } => {
                self.exec_drop_publication(&name, if_exists)
            }
            Statement::CreateSubscription(s) => self.exec_create_subscription(s),
            Statement::DropSubscription { name, if_exists } => {
                self.exec_drop_subscription(&name, if_exists)
            }
            // v6.1.7 — WAIT FOR WAL POSITION needs `lag_state`,
            // which lives in spg-server's ServerState. The engine
            // surfaces a clear error; the server-layer dispatch
            // intercepts the SQL before it reaches the engine on
            // a server build, so this arm only fires for
            // engine-only callers (spg-embedded, lib tests).
            Statement::WaitForWalPosition { .. } => Err(EngineError::Unsupported(
                "WAIT FOR WAL POSITION must be handled by the server layer".into(),
            )),
            // v6.2.0 — ANALYZE recomputes per-column histograms.
            Statement::Analyze(target) => self.exec_analyze(target.as_deref()),
            // v7.39.9 — MySQL's `RENAME TABLE a TO b [, c TO d]`, which
            // is the spelling a MySQL migration writes. Each pair goes
            // through the same rename PostgreSQL's `ALTER TABLE …
            // RENAME TO` uses, so the two cannot come to disagree.
            Statement::RenameTables(pairs) => {
                for (from, to) in pairs {
                    self.exec_alter_table_subaction(
                        &from,
                        spg_sql::ast::AlterTableTarget::RenameTable { new: to },
                    )?;
                }
                Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: self.catalog_change_is_committed(),
                })
            }
            // v7.39 (round 535) — REINDEX / CLUSTER. SPG has neither index
            // bloat to rebuild nor a clustering order to impose, so the
            // work is a no-op — but PG VALIDATES the target, and both
            // statements were swallowed at parse time AND intercepted at
            // the wire, so `REINDEX TABLE typo` answered `REINDEX`. A
            // maintenance script that misspells a table was told it
            // succeeded.
            Statement::Maintain {
                kind,
                concurrently,
                target,
            } => {
                use spg_sql::ast::MaintainKind;
                if concurrently {
                    self.require_no_transaction_block(match kind {
                        MaintainKind::ClusterRelation => "CLUSTER",
                        _ => "REINDEX CONCURRENTLY",
                    })?;
                }
                match (kind, target.as_deref()) {
                    (MaintainKind::ReindexRelation | MaintainKind::ClusterRelation, Some(t)) => {
                        // An INDEX is a relation too — `REINDEX INDEX ix`
                        // names one, and looking only at tables refused a
                        // name that is right there.
                        let is_index = self
                            .active_catalog()
                            .table_names()
                            .iter()
                            .filter_map(|n| self.active_catalog().get(n))
                            .any(|tbl| {
                                tbl.indices().iter().any(|i| i.name.eq_ignore_ascii_case(t))
                            });
                        if !is_index && self.active_catalog().get(t).is_none() {
                            return Err(EngineError::Storage(
                                spg_storage::StorageError::TableNotFound { name: t.into() },
                            ));
                        }
                    }
                    (MaintainKind::ReindexSchema, Some(t)) => {
                        if !spg_storage::is_builtin_schema(t)
                            && !self.active_catalog().schema_exists(t)
                        {
                            return Err(EngineError::Unsupported(alloc::format!(
                                "schema \"{t}\" does not exist"
                            )));
                        }
                    }
                    // `REINDEX SYSTEM` / `REINDEX DATABASE` / a bare
                    // `CLUSTER` name nothing to check.
                    _ => {}
                }
                Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: false,
                })
            }
            // v7.39 (round 169) — VACUUM does real work under the MVCC
            // gate (tombstoned versions are actual bloat); the pre-MVCC
            // parse-time no-op silently ignored a customer's manual
            // reclaim. Gate-off stays a provable no-op inside vacuum.
            Statement::Vacuum { table, analyze } => {
                // PG 18.4, measured: every VACUUM form — bare, with a
                // table, and VACUUM ANALYZE — is refused inside a
                // transaction block with 25001, while a plain ANALYZE is
                // allowed. Reclaiming storage cannot be rolled back, so
                // it must not be able to join a transaction that can.
                self.require_no_transaction_block("VACUUM")?;
                match &table {
                    Some(t) => {
                        // v7.39 (round 535) — PG refuses a VACUUM whose
                        // relation does not exist; `vacuum_one_table`
                        // simply found nothing to do and said nothing,
                        // so a typo'd table reported success.
                        if self.active_catalog().get(t).is_none() {
                            return Err(EngineError::Storage(
                                spg_storage::StorageError::TableNotFound { name: t.clone() },
                            ));
                        }
                        self.vacuum_one_table(t);
                    }
                    None => {
                        let _ = self.vacuum_pass(false);
                    }
                }
                if analyze {
                    self.exec_analyze(table.as_deref())?;
                }
                Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: false,
                })
            }
            // v7.37.17 (17.6 sibling) — TRUNCATE [TABLE] <t>[, ...]
            // [RESTART IDENTITY] [CASCADE]. Clears every row from
            // each named table. CASCADE currently accepts the syntax
            // + records the flag; the FK-referring cascade walk lands
            // when FK-cascade delete surface gets extended to
            // multi-relation batching (v7.38).
            Statement::Truncate {
                tables,
                restart_identity,
                cascade,
                only,
            } => {
                for t in &tables {
                    self.bump_table_change(t);
                }
                // 9.0.4 — `cascade` used to be recorded and dropped here.
                // It decides whether emptying a table that another one
                // references is refused or takes that one with it, so
                // the flag has to reach the truncate.
                self.exec_truncate(tables.as_slice(), restart_identity, only, cascade)
            }
            // v6.7.3 — COMPACT COLD SEGMENTS.
            Statement::CompactColdSegments => self.exec_compact_cold_segments(),
            // v7.12.1 — SET / RESET session parameter. Engine
            // tracks the value in `session_params`; FTS dispatcher
            // reads `default_text_search_config`. Everything else
            // is a recorded no-op (PG dump compat).
            Statement::SetParameter { name, value, local } => {
                // v7.39 (round 501) — a name PG18 does not know, or one a
                // session cannot change, is an error there and was
                // silently accepted here (round 500).
                if let Some(msg) = self.reject_unsettable_guc(&name) {
                    return Err(EngineError::Unsupported(msg));
                }
                if let Some(msg) = Self::null_set_rejection(&name, &value) {
                    return Err(EngineError::Unsupported(msg));
                }
                // v7.38 (read01) — SPG serves the wire as UTF8, so a
                // non-UTF8 client_encoding can't be honoured (the bytes
                // stay UTF8). Reject it rather than silently store a value
                // that would mislabel the stream; an unusable name is
                // rejected the way PG rejects an invalid one.
                if name.eq_ignore_ascii_case("client_encoding") {
                    let v: &str = match &value {
                        spg_sql::ast::SetValue::String(s)
                        | spg_sql::ast::SetValue::Ident(s)
                        | spg_sql::ast::SetValue::Number(s) => s.as_str(),
                        spg_sql::ast::SetValue::Default => "UTF8",
                        spg_sql::ast::SetValue::Null => "NULL",
                    };
                    // 8.0.2 — PostgreSQL's own encoding-name cleaning:
                    // keep the ALPHANUMERICS, drop everything else,
                    // compare case-insensitively. This filter kept
                    // only `-` and `_`, so a value arriving wrapped in
                    // quotes did not match and the connection was
                    // refused — which is every asyncpg connection, as
                    // it writes `client_encoding` as `'utf-8'` with
                    // the quotes inside the value.
                    //
                    // Measured against PG 18.6 through asyncpg, one
                    // connection per row:
                    //
                    //   'utf-8'     UTF8      u t f 8   UTF8
                    //   utf-8       UTF8      utf@8     UTF8
                    //   'UNICODE'   UTF8      'latin1'  LATIN1
                    //
                    // Not a general unwrap of startup values: measured
                    // the same way, `application_name = 'hello'` reads
                    // back as `'hello'` on PG, quotes and all, and
                    // `a;b` reads back verbatim. The leniency belongs
                    // to encoding NAMES, and only there.
                    let norm: alloc::string::String = v
                        .trim()
                        .chars()
                        .filter(char::is_ascii_alphanumeric)
                        .map(|c| c.to_ascii_uppercase())
                        .collect();
                    if !matches!(norm.as_str(), "UTF8" | "UNICODE") {
                        return Err(EngineError::Unsupported(alloc::format!(
                            "invalid value for parameter \"client_encoding\": \"{v}\" \
                             (SPG serves UTF8 only)"
                        )));
                    }
                    // 8.0.2 — store the CANONICAL spelling, as PG does
                    // and as `timezone` below already did.
                    //
                    // The value was validated and then stored verbatim,
                    // so `SET client_encoding = 'utf-8'` read back as
                    // `utf-8` where PostgreSQL 18.6 reads back `UTF8`.
                    // A client that sets an encoding and reads it back
                    // to check — which is the only way to tell
                    // "applied" from "silently ignored" — cannot tell
                    // those two apart when the readback is the string
                    // it sent.
                    let canon = spg_sql::ast::SetValue::String("UTF8".into());
                    if local {
                        self.set_local_param("client_encoding".into(), canon);
                    } else {
                        self.set_param_in_session("client_encoding".into(), canon);
                    }
                    return Ok(QueryResult::CommandOk {
                        affected: 0,
                        modified_catalog: false,
                    });
                }
                // v7.38 (read01 P3.17) — reject a clearly-invalid value for
                // a handful of well-known typed GUCs (`SET work_mem =
                // 'bogus'` errors like PG). Unknown GUCs stay accept-and-
                // record for pg_dump compat.
                if let spg_sql::ast::SetValue::String(s)
                | spg_sql::ast::SetValue::Ident(s)
                | spg_sql::ast::SetValue::Number(s) = &value
                {
                    validate_known_guc(&name, s)?;
                    // v7.39 (tz epic) — timezone accepts UTC / fixed
                    // offsets / abbreviations (resolve_zone_offset) and
                    // IANA names (host tzdb); anything else is PG's
                    // invalid-parameter error. Named zones store their
                    // canonical spelling (SHOW returns 'Asia/Tokyo'
                    // after SET 'asia/tokyo').
                    if name.eq_ignore_ascii_case("timezone")
                        || name.eq_ignore_ascii_case("time zone")
                    {
                        let canon = self.canonicalize_timezone(s)?;
                        let local = local;
                        if local {
                            self.set_local_param(
                                "timezone".into(),
                                spg_sql::ast::SetValue::String(canon),
                            );
                        } else {
                            self.set_param_in_session(
                                "timezone".into(),
                                spg_sql::ast::SetValue::String(canon),
                            );
                        }
                        return Ok(QueryResult::CommandOk {
                            affected: 0,
                            modified_catalog: false,
                        });
                    }
                }
                // v7.38 (read01 P3.19) — `SET LOCAL` scopes the change to
                // the current transaction: record the prior value in the
                // undo log so COMMIT / ROLLBACK (and ROLLBACK TO) restore
                // it. Outside a transaction block it has no lasting effect
                // (PG scopes it to the implicit single-statement txn), so
                // it is dropped rather than persisted to the session.
                if local {
                    self.set_local_param(name, value);
                } else {
                    self.set_param_in_session(name, value);
                }
                Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: false,
                })
            }
            // v7.38 轴 4 — `SET TRANSACTION ISOLATION LEVEL …`. The
            // surface is recorded on `Engine::current_isolation_level`
            // and visible via `SHOW transaction_isolation`. Behavioural
            // v7.39 — this comment used to end "today every level reads
            // as effective READ COMMITTED". That stopped being true in
            // v7.37.15, which caches the BEGIN snapshot for RR/SER;
            // measured against PG 18.6, an open REPEATABLE READ
            // transaction does not see a concurrent commit and a READ
            // COMMITTED one does. The comment outlived the code by
            // three versions.
            Statement::SetTransaction { modes } => self.apply_set_transaction(modes),
            // v7.38 轴 4 surface expansion — `SHOW <parameter>`
            // returns a 1-row 1-column TEXT result (the PG psql
            // wire shape). The handler dispatches per-name:
            //
            // 1. transaction_isolation — direct read of
            //    current_isolation_level (the v7.38 axis-4 surface).
            // 2. PG preset / engine-tracked params — values mirror
            //    pg_catalog.pg_settings to keep ORM /
            //    driver-connect probes happy (sqlx asks
            //    server_version + standard_conforming_strings +
            //    client_encoding; npgsql asks application_name;
            //    asyncpg asks search_path). Any
            //    SET-tracked override on self.sess().session_params wins.
            // 3. Anything else — error with a list-pointer to
            //    pg_settings (which lists every recognised name).
            Statement::ShowParameter(name) => self.exec_show_parameter(name),
            // v7.14.0 — MySQL multi-assignment SET. Each pair runs
            // through `set_session_param` so engine-known params
            // (FOREIGN_KEY_CHECKS, session_replication_role, …) take
            // effect; unknown pairs (including `@VAR` LHS from the
            // mysqldump preamble) are recorded then ignored.
            Statement::SetParameterList(pairs) => {
                // Same validation as the single form (round 501).
                for (name, value) in &pairs {
                    if let Some(msg) = self.reject_unsettable_guc(name) {
                        return Err(EngineError::Unsupported(msg));
                    }
                    if let Some(msg) = Self::null_set_rejection(name, value) {
                        return Err(EngineError::Unsupported(msg));
                    }
                }
                for (name, value) in pairs {
                    self.set_session_param(name, value);
                }
                Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: false,
                })
            }
            // v7.12.4 — CREATE FUNCTION / CREATE TRIGGER / DROP …
            // for the PL/pgSQL trigger surface. exec_* methods are
            // defined alongside the existing CREATE handlers below.
            Statement::CreateFunction(s) => self.exec_create_function(s),
            Statement::CreateTrigger(s) => self.exec_create_trigger(s),
            Statement::DropTrigger {
                name,
                table,
                if_exists,
            } => self.exec_drop_trigger(&name, &table, if_exists),
            Statement::CreateRule(s) => self.exec_create_rule(s),
            Statement::DropRule {
                name,
                table,
                if_exists,
            } => self.exec_drop_rule(&name, &table, if_exists),
            Statement::DropFunction {
                name,
                args,
                if_exists,
            } => self.exec_drop_function(&name, args.as_deref(), if_exists),
            Statement::CreateSequence(s) => self.exec_create_sequence(s),
            Statement::AlterSequence(s) => self.exec_alter_sequence(s),
            Statement::DropSequence { names, if_exists } => {
                self.exec_drop_sequence(&names, if_exists)
            }
            Statement::CreateView(s) => self.exec_create_view(s),
            Statement::DropView {
                names,
                if_exists,
                cascade,
            } => self.exec_drop_view(&names, if_exists, cascade),
            Statement::CreateMaterializedView(s) => self.exec_create_materialized_view(s),
            Statement::RefreshMaterializedView { name, with_data } => {
                self.exec_refresh_materialized_view(&name, with_data)
            }
            Statement::DropMaterializedView { names, if_exists } => {
                self.exec_drop_materialized_view(&names, if_exists)
            }
            Statement::CreateType(s) => self.exec_create_type(s),
            Statement::CommentOn {
                kind,
                name,
                comment,
            } => self.exec_comment_on(&kind, &name, comment.as_deref()),
            Statement::AlterTypeRenameValue {
                type_name,
                old,
                new,
            } => {
                self.active_catalog_mut()
                    .rename_enum_value(&type_name, &old, &new)
                    .map_err(EngineError::Storage)?;
                Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: self.catalog_change_is_committed(),
                })
            }
            Statement::AlterTypeAddValue {
                type_name,
                label,
                if_not_exists,
                position,
            } => {
                let added = self
                    .active_catalog_mut()
                    .add_enum_value(&type_name, &label, if_not_exists, position)
                    .map_err(EngineError::Storage)?;
                Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: added,
                })
            }
            Statement::DropType { names, if_exists } => self.exec_drop_type(&names, if_exists),
            Statement::CreateDomain(s) => self.exec_create_domain(s),
            Statement::AlterDomain { name, action } => self.exec_alter_domain(&name, action),
            Statement::DropDomain { names, if_exists } => self.exec_drop_domain(&names, if_exists),
            Statement::CreateSchema {
                name,
                if_not_exists,
            } => self.exec_create_schema(name, if_not_exists),
            Statement::DropSchema {
                names,
                if_exists,
                cascade,
            } => self.exec_drop_schema(&names, if_exists, cascade),
            Statement::ResetParameter(target) => {
                match target {
                    // v7.39 (round 320, V53) — RESET ALL resets GUCs. It
                    // must NOT throw away the two internal keys the server
                    // parks in the same map: the connection's login
                    // identity and its database. PG has no way to reset
                    // those with RESET ALL (they are not GUCs), and
                    // clearing them here made `current_user` fall back to
                    // the admin default mid-session.
                    None => self.reset_all_in_session(),
                    Some(name) => {
                        self.clear_param_in_session(&name);
                    }
                }
                self.refresh_render_style();
                Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: false,
                })
            }
        };
        self.enforce_row_limit(result)
    }
}

impl Engine {
    /// v7.39 (round 249) — resolve the effective COPY FROM target column
    /// list, running PG's pre-file checks in PG's order: the relation
    /// must exist, an explicit column must exist on it, and no column
    /// may appear twice — all before a single data row is looked at.
    ///
    /// # Errors
    /// `relation "t" does not exist`, `column "x" of relation "t" does
    /// not exist` (42703), `column "x" specified more than once` (42701).
    /// v7.39 (round 343, V40) — store a file the host just read as a
    /// large object. The host does the IO (the engine is `no_std`); the
    /// catalog side is the same `create_large_object` the rest of the
    /// lo_* family uses, so an imported object is indistinguishable from
    /// one built with `lo_from_bytea`.
    pub fn lo_import_bytes(
        &mut self,
        want_oid: u32,
        data: alloc::vec::Vec<u8>,
    ) -> Result<u32, EngineError> {
        self.active_catalog_mut()
            .create_large_object(want_oid, data)
            .map_err(EngineError::Unsupported)
    }

    /// v7.39 (round 343, V40) — the bytes the host is about to write out.
    /// PG's message for a missing object, verbatim.
    pub fn lo_export_bytes(&self, oid: u32) -> Result<alloc::vec::Vec<u8>, EngineError> {
        self.active_catalog()
            .large_object(oid)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| {
                EngineError::Unsupported(alloc::format!("large object {oid} does not exist"))
            })
    }

    /// 9.0.3 — the relation a COPY FROM fills and the columns each row
    /// carries, checked in PostgreSQL's order before a data row is looked
    /// at: the relation exists, every written column exists on it, and no
    /// column is written twice. A written schema is final
    /// ([`spg_storage::Catalog::get_written`]): `COPY public.t` filled the
    /// search path's `t` when another schema ahead of `public` had one.
    ///
    /// # Errors
    /// `relation "t" does not exist`, `column "x" of relation "t" does
    /// not exist` (42703), `column "x" specified more than once` (42701).
    pub fn copy_target(
        &self,
        tx_id: TxId,
        table: &str,
        qualified: bool,
        columns: Option<&[alloc::string::String]>,
    ) -> Result<crate::copy_from::CopyTarget, EngineError> {
        let shown = spg_sql::namespace::display_key(table);
        let table_ref = self
            .catalog_of_tx(tx_id)
            .get_written(table, qualified)
            .ok_or_else(|| {
                EngineError::Storage(spg_storage::StorageError::TableNotFound {
                    name: shown.clone(),
                })
            })?;
        let schema_cols = &table_ref.schema().columns;
        let names = match columns {
            None => schema_cols.iter().map(|c| c.name.clone()).collect(),
            Some(cols) => {
                for (i, name) in cols.iter().enumerate() {
                    if !schema_cols
                        .iter()
                        .any(|c| c.name.eq_ignore_ascii_case(name))
                    {
                        return Err(EngineError::Unsupported(alloc::format!(
                            "column \"{name}\" of relation \"{shown}\" does not exist"
                        )));
                    }
                    if cols[..i].iter().any(|p| p.eq_ignore_ascii_case(name)) {
                        return Err(EngineError::Unsupported(alloc::format!(
                            "column \"{name}\" specified more than once"
                        )));
                    }
                }
                cols.to_vec()
            }
        };
        Ok(crate::copy_from::CopyTarget {
            table: alloc::string::String::from(table),
            qualified,
            columns: columns.map(<[alloc::string::String]>::to_vec),
            names,
            table_columns: schema_cols.iter().map(|c| c.name.clone()).collect(),
        })
    }

    /// 9.0.3 — what becomes of one decoded COPY FROM row: the INSERT to
    /// run, or a skip under `ON_ERROR`.
    ///
    /// PostgreSQL runs each column's input function before the row is
    /// stored, and `ON_ERROR ignore` skips exactly the rows where one
    /// fails; a row that converts but breaks a constraint still ends the
    /// COPY. So under `ignore` each cell is read as its column's type
    /// first — the same conversion the INSERT's string literal goes
    /// through — and the first cell that fails names the column and value
    /// the notice reports.
    ///
    /// # Errors
    /// A row with the wrong number of values; more rows skipped than
    /// `REJECT_LIMIT` allows.
    pub fn copy_row(
        &self,
        tx_id: TxId,
        target: &crate::copy_from::CopyTarget,
        errors: &mut crate::copy_from::CopyRowErrors,
        line: u64,
        values: &[Option<alloc::string::String>],
    ) -> Result<crate::copy_from::CopyRowAction, EngineError> {
        use crate::copy_from::CopyRowAction;
        if let Err(e) = target.check_arity(values) {
            if errors.drops_any_failure() {
                return Ok(CopyRowAction::Skip(None));
            }
            return Err(e);
        }
        if errors.checks_input()
            && let Some((column, value)) = self.copy_input_failure(tx_id, target, values)
        {
            return errors.skip(line, &column, &value).map(CopyRowAction::Skip);
        }
        Ok(CopyRowAction::Insert(target.insert_sql(values)))
    }

    /// The first cell its column's type cannot read, as (column, value).
    fn copy_input_failure(
        &self,
        tx_id: TxId,
        target: &crate::copy_from::CopyTarget,
        values: &[Option<alloc::string::String>],
    ) -> Option<(alloc::string::String, alloc::string::String)> {
        let table = self
            .catalog_of_tx(tx_id)
            .get_written(&target.table, target.qualified)?;
        let cols = &table.schema().columns;
        for (name, cell) in target.names.iter().zip(values) {
            let Some(text) = cell else { continue };
            let Some((pos, col)) = cols
                .iter()
                .enumerate()
                .find(|(_, c)| c.name.eq_ignore_ascii_case(name))
            else {
                continue;
            };
            if crate::conversions::coerce_value(Value::text(text.clone()), col.ty, &col.name, pos)
                .is_err()
            {
                return Some((col.name.clone(), text.clone()));
            }
        }
        None
    }

    /// v7.39 (round 249) — execute a parsed `COPY … FROM '<file>'` whose
    /// file contents the HOST has already read (the engine is no_std and
    /// performs no I/O). Outside an explicit transaction the rows are
    /// wrapped in one, so a bad row aborts the whole COPY exactly as in PG.
    ///
    /// `table` is the relation as SQL writes it: `t` is looked for along
    /// the search path, `public.t` / `sa.t` name that schema's. The
    /// notices `ON_ERROR ignore` raises are queued for
    /// [`Self::take_notices`].
    ///
    /// # Errors
    /// The failing row's INSERT error propagates (after rollback).
    pub fn copy_from_buffer(
        &mut self,
        table: &str,
        columns: Option<&[alloc::string::String]>,
        options: &spg_sql::ast::CopyOptions,
        data: impl AsRef<[u8]>,
    ) -> Result<QueryResult, EngineError> {
        let qualified = table.trim().rsplit_once('.').is_some();
        let key = spg_sql::namespace::key_from_text(table);
        let target = self.copy_target(crate::IMPLICIT_TX, &key, qualified, columns)?;
        let rows =
            crate::copy_from::CopyFromReader::new(options, &target)?.read_all(data.as_ref())?;
        let mut errors = crate::copy_from::CopyRowErrors::new(options);
        let mut notices = alloc::vec::Vec::new();
        // 9.2.0 — this session's transaction, not any connection's.
        let wrap = !errors.drops_any_failure() && !self.is_tx_open(crate::IMPLICIT_TX);
        if wrap {
            self.execute("BEGIN")?;
        }
        let mut affected: usize = 0;
        let outcome = (|| {
            for (line, values) in &rows {
                let insert =
                    match self.copy_row(crate::IMPLICIT_TX, &target, &mut errors, *line, values)? {
                        crate::copy_from::CopyRowAction::Insert(sql) => sql,
                        crate::copy_from::CopyRowAction::Skip(notice) => {
                            notices.extend(notice);
                            continue;
                        }
                    };
                match self.execute(&insert) {
                    Ok(QueryResult::CommandOk { affected: n, .. }) => affected += n,
                    Ok(_) => affected += 1,
                    Err(_) if errors.drops_any_failure() => {}
                    Err(e) => return Err(e),
                }
            }
            Ok(())
        })();
        if let Err(e) = outcome {
            if wrap {
                // The row's error is the one the client needs; a failed
                // ROLLBACK leaves nothing further to undo.
                let _ = self.execute("ROLLBACK");
            }
            return Err(e);
        }
        if wrap {
            self.execute("COMMIT")?;
        }
        notices.extend(errors.closing_notice());
        self.queue_notices(notices);
        Ok(QueryResult::CommandOk {
            affected,
            modified_catalog: false,
        })
    }

    /// v7.39 (round 252) — render a `COPY … TO '<file>'` payload for the
    /// HOST to write (the engine is no_std and performs no I/O). Returns
    /// the encoded bytes (one line per record, trailing newline) and the
    /// DATA row count for the `COPY n` tag — the HEADER line, when
    /// present, is part of the payload but not of the count.
    ///
    /// # Errors
    /// Same surface as `COPY … TO STDOUT` (missing relation / column,
    /// CSV-mode option refusals).
    pub fn copy_to_buffer(
        &mut self,
        tx_id: TxId,
        table: &str,
        table_qualified: bool,
        columns: Option<&[alloc::string::String]>,
        query: Option<&Statement>,
        options: &spg_sql::ast::CopyOptions,
    ) -> Result<(alloc::string::String, usize), EngineError> {
        // 9.0.3 — read as `tx_id`'s statements do, so a table created
        // earlier in the same transaction is there.
        let saved = self.current_tx;
        self.current_tx = Some(tx_id);
        let result = self.exec_copy_to(
            table,
            table_qualified,
            columns,
            query,
            options,
            CancelToken::none(),
        );
        self.current_tx = saved;
        let result = result?;
        let QueryResult::Rows { rows, .. } = result else {
            return Err(EngineError::Unsupported(
                "COPY TO rendered a non-row result".into(),
            ));
        };
        let mut payload = alloc::string::String::new();
        for row in &rows {
            if let Some(Value::Text(line)) = row.values.first() {
                payload.push_str(line);
            }
            payload.push('\n');
        }
        let data_rows = rows.len().saturating_sub(usize::from(options.header));
        Ok((payload, data_rows))
    }

    /// `COPY table [(cols)] TO STDOUT` — render the visible rows
    /// in COPY text format (tab-separated, `\N` nulls, backslash
    /// escapes) as a single-text-column result set. Embedded
    /// consumers read the lines directly; the wire layer streams
    /// CopyData frames from them.
    fn exec_copy_to(
        &mut self,
        table_name: &str,
        table_qualified: bool,
        columns: Option<&[String]>,
        query: Option<&Statement>,
        options: &spg_sql::ast::CopyOptions,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        // v7.39 (read01 round 94) — `COPY (<query>) TO STDOUT`: run the inner
        // statement and render its result set with the same per-format cell
        // encoder the table form uses.
        if let Some(q) = query {
            return self.exec_copy_to_query(q, options, cancel);
        }
        let tx = self.current_tx.unwrap_or(crate::IMPLICIT_TX);
        let target = self.copy_target(tx, table_name, table_qualified, columns)?;
        let encoder = crate::copy::CopyToEncoder::new(options, &target.names, Some(&target))?;
        let style = self.render_style();
        let tz = self.session_tz();
        let table = self
            .active_catalog()
            .get_written(table_name, table_qualified)
            .ok_or_else(|| {
                EngineError::Storage(spg_storage::StorageError::TableNotFound {
                    name: spg_sql::namespace::display_key(table_name),
                })
            })?;
        let schema_cols = &table.schema().columns;
        // The FORCE_QUOTE mask, like every cell, follows the emitted column
        // order (the projection), not the table order.
        let positions: alloc::vec::Vec<(usize, spg_storage::DataType)> = target
            .names
            .iter()
            .filter_map(|n| {
                schema_cols
                    .iter()
                    .position(|c| c.name.eq_ignore_ascii_case(n))
                    .map(|p| (p, schema_cols[p].ty))
            })
            .collect();
        let snap = self.current_snapshot();
        let mut out_rows: alloc::vec::Vec<spg_storage::Row<'static>> = alloc::vec::Vec::new();
        // HEADER: the selected column names as the first line, encoded
        // per the same format rules (a name is never NULL).
        if options.header {
            let names: alloc::vec::Vec<Option<String>> =
                target.names.iter().cloned().map(Some).collect();
            out_rows.push(spg_storage::Row::new(alloc::vec![Value::text(
                encoder.encode(&names)
            )]));
        }
        let encode = |row: &spg_storage::Row<'_>| {
            let cells: alloc::vec::Vec<Option<String>> = positions
                .iter()
                .map(|&(p, ty)| {
                    row.values
                        .get(p)
                        .and_then(|v| crate::copy::copy_cell_text(v, Some(ty), &style, &tz))
                })
                .collect();
            encoder.encode(&cells)
        };
        for (_, row) in table.scan_visible(&snap) {
            cancel.check()?;
            out_rows.push(spg_storage::Row::new(alloc::vec![Value::text(encode(row))]));
        }
        for row in self.iter_cold_rows_of_table(table) {
            cancel.check()?;
            out_rows.push(spg_storage::Row::new(alloc::vec![Value::text(encode(
                &row
            ))]));
        }
        Ok(QueryResult::Rows {
            columns: alloc::vec![spg_storage::ColumnSchema::new(
                String::from("copy"),
                spg_storage::DataType::Text,
                false,
            )],
            rows: out_rows,
        })
    }

    /// v7.39 (read01 round 94) — the `COPY (<query>) TO STDOUT` renderer.
    /// Executes the inner statement and encodes its result set into a single
    /// `copy` text column (one row per COPY line, header first when asked),
    /// exactly like the table form's tail — the difference is only where the
    /// rows and their column types come from.
    fn exec_copy_to_query(
        &mut self,
        query: &Statement,
        options: &spg_sql::ast::CopyOptions,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let (result_cols, result_rows) = match self.dispatch_stmt_inner(query.clone(), cancel)? {
            QueryResult::Rows { columns, rows } => (columns, rows),
            _ => {
                return Err(EngineError::Unsupported(
                    "COPY (query) source did not produce a result set".into(),
                ));
            }
        };
        let style = self.render_style();
        let tz = self.session_tz();
        let out_names: alloc::vec::Vec<alloc::string::String> =
            result_cols.iter().map(|c| c.name.clone()).collect();
        let encoder = crate::copy::CopyToEncoder::new(options, &out_names, None)?;
        let encode_cells = |cells: &[Option<alloc::string::String>]| encoder.encode(cells);
        let cell_text = |v: &Value, ty: spg_storage::DataType| {
            crate::copy::copy_cell_text(v, Some(ty), &style, &tz)
        };
        let mut out_rows: alloc::vec::Vec<spg_storage::Row<'static>> = alloc::vec::Vec::new();
        if options.header {
            let names: alloc::vec::Vec<Option<alloc::string::String>> =
                result_cols.iter().map(|c| Some(c.name.clone())).collect();
            out_rows.push(spg_storage::Row::new(alloc::vec![Value::text(
                encode_cells(&names)
            )]));
        }
        for row in &result_rows {
            cancel.check()?;
            let cells: alloc::vec::Vec<Option<alloc::string::String>> = result_cols
                .iter()
                .enumerate()
                .map(|(p, c)| row.values.get(p).and_then(|v| cell_text(v, c.ty)))
                .collect();
            out_rows.push(spg_storage::Row::new(alloc::vec![Value::text(
                encode_cells(&cells)
            )]));
        }
        Ok(QueryResult::Rows {
            columns: alloc::vec![spg_storage::ColumnSchema::new(
                alloc::string::String::from("copy"),
                spg_storage::DataType::Text,
                false,
            )],
            rows: out_rows,
        })
    }
}

impl Engine {
    /// PG's `PreventInTransactionBlock`: statements whose effect no
    /// rollback can undo are refused inside an explicit transaction with
    /// 25001, naming themselves in the message.
    ///
    /// The witness is THIS connection's slot, not the global
    /// `in_transaction()`: the engine is shared, so a global check would
    /// refuse an autocommit VACUUM merely because a different connection
    /// had a transaction open. Same predicate `DISCARD ALL` already uses.
    /// Whether a catalog change this statement made is already committed,
    /// i.e. THIS connection is not inside an explicit transaction block.
    ///
    /// It rides out on `QueryResult::modified_catalog`, and the server
    /// takes it as "persist and audit this now": in no-WAL mode it drives
    /// the snapshot write, and it gates the audit append in every mode.
    ///
    /// The witness has to be this connection's slot. Asking the
    /// engine-wide `in_transaction()` — true while ANY connection holds a
    /// transaction — reported an autocommit DDL as uncommitted, and both
    /// consequences were measured in round 795: the statement was missing
    /// from the audit log entirely, and after `kill -9` plus a restart the
    /// table it created was gone, having been acked to the client. A
    /// second connection idling inside a BEGIN was the whole cause.
    pub(crate) fn catalog_change_is_committed(&self) -> bool {
        !self.current_tx.is_some_and(|tx| self.is_tx_open(tx))
    }

    pub(crate) fn require_no_transaction_block(&self, what: &str) -> Result<(), EngineError> {
        if self.current_tx.is_some_and(|tx| self.is_tx_open(tx)) {
            return Err(EngineError::Unsupported(alloc::format!(
                "{what} cannot run inside a transaction block"
            )));
        }
        Ok(())
    }
}
