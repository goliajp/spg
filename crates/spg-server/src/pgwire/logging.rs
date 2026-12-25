use spg_engine::{EngineError, QueryResult};

use crate::ServerState;

use super::{
    Logged, flush_deferred_begin, implicit_commit, log_abandoned_transaction, log_row_redo_commit,
    log_rows_so_far, names_a_subscription,
};

/// Log what `sql` just did on this connection: its WAL record (or the
/// no-WAL snapshot) and its audit entry.
///
/// 9.2.0 — called under the engine guard the statement ran under, so the
/// log holds statements in the order they ran. It was called after the
/// guard was released, and another connection's statement could be
/// logged in between: two connections racing non-commuting UPDATEs of one
/// row recovered to a different value than they had run to (the
/// `racing_updates_recover_to_the_value_they_ran_to` pin, two runs in
/// three). Nothing here waits on the disk; the fsync the caller still
/// owes is in the returned [`Logged`].
/// 9.2.0 (N4c) — end the transaction a split COMMIT prepared, now that
/// its rows are in the log; or, when the log could not take them, leave
/// it failed for the ROLLBACK that ends it. A no-op after any other statement.
fn settle_prepared_commit(engine: &mut spg_engine::Engine, logged: bool) {
    if !engine.commit_prepared() {
        return;
    }
    if logged {
        let _ = engine.finish_prepared_commit(); // a prepared COMMIT has nothing left to refuse
    } else {
        engine.abandon_prepared_commit();
    }
}

pub(crate) fn log_wire_statement(
    state: &ServerState,
    engine: &mut spg_engine::Engine,
    sql: &str,
    result: &Result<QueryResult, EngineError>,
    conn_state: &crate::ConnState,
) -> std::io::Result<Logged> {
    log_ran(state, engine, sql, result, false, conn_state)
}

/// [`log_wire_statement`] for a statement known to have `writes`, whatever
/// its text and its answer say.
pub(super) fn log_ran(
    state: &ServerState,
    engine: &mut spg_engine::Engine,
    sql: &str,
    result: &Result<QueryResult, EngineError>,
    writes: bool,
    conn_state: &crate::ConnState,
) -> std::io::Result<Logged> {
    let start = engine
        .implicit_dependencies_pending()
        .then(crate::wal::wal_lsn_position);
    let records = (|| {
        let first = implicit_commit::log(state, engine, conn_state)?;
        let mut logged = log_own_records(state, engine, sql, result, writes, conn_state)?;
        logged.flush_to = logged.flush_to.max(first.flush_to);
        Ok(logged)
    })();
    let logged = match (start, records) {
        (Some(start), Ok(mut logged)) => {
            if let Some(end) = logged.flush_to.take()
                && let Err(e) = crate::wal::wal_flush_to(state, end)
            {
                let undo = engine.take_statement_undo();
                crate::wal::undo_unsynced_group(state, engine, start, end, undo);
                engine.finish_implicit_dependencies(false);
                return Err(e);
            }
            Ok(logged)
        }
        (Some(_), Err(e)) => {
            if let Some(undo) = engine.take_statement_undo() {
                engine.apply_statement_undo(undo);
            }
            Err(e)
        }
        (_, logged) => logged,
    };
    engine.finish_implicit_dependencies(logged.is_ok());
    logged
}

fn log_own_records(
    state: &ServerState,
    engine: &mut spg_engine::Engine,
    sql: &str,
    result: &Result<QueryResult, EngineError>,
    writes: bool,
    conn_state: &crate::ConnState,
) -> std::io::Result<Logged> {
    let moved = engine.take_counters_moved();
    // 9.2.0 — what ran, not what was asked for.
    let logged_as = engine.statement_logged_as().map(String::from);
    let sql = if engine.statement_ran_as_rollback() {
        "ROLLBACK"
    } else {
        logged_as.as_deref().unwrap_or(sql)
    };
    let tx_id = conn_state.tx_id;
    let edge = crate::wal_tx_edge(sql);
    let open_now = engine.is_tx_open(tx_id);
    // 9.2.0 (S1) — a transaction logged as its rows that just had to run a
    // statement alone: its rows so far go in first, inside it.
    if let Some(rows) = engine.take_row_redo_handover() {
        log_rows_so_far(state, engine, conn_state, &rows)?;
    }
    // 9.2.0 (S1/S2) — the COMMIT of a transaction logged as its rows, or
    // a statement outside a transaction logged as its rows.
    if result.is_ok()
        && (edge == crate::TxEdge::Closes || (!open_now && edge == crate::TxEdge::Neither))
        && let Some(rows) = engine.take_committed_row_changes()
        && !rows.is_empty()
    {
        if edge == crate::TxEdge::Neither && state.audit_path.is_some() {
            crate::append_audit_pub(state, sql)?;
        }
        let logged = log_row_redo_commit(state, engine, conn_state, &rows);
        settle_prepared_commit(engine, logged.is_ok());
        return logged;
    }
    // 9.2.0 (N4c) — a split COMMIT with no rows to log ends once its record
    // is in the log: ending it first let a waiter for its rows run and log
    // ahead of it, and recovery replayed the two the other way round
    let prepared = engine.commit_prepared();
    let logged = log_statement(
        state,
        engine,
        sql,
        result,
        conn_state,
        (moved, edge, prepared, writes),
    );
    settle_prepared_commit(engine, logged.is_ok());
    logged
}

/// Whether the log keeps statement `sql`, which just answered `result`.
pub(crate) fn is_logged(
    engine: &spg_engine::Engine,
    sql: &str,
    result: &Result<QueryResult, EngineError>,
) -> bool {
    match result {
        // rows answered by a DML-shaped text (`INSERT … RETURNING`), by a
        // call whose effect has to survive a crash (`nextval`, `set_config`,
        // the large objects) or by a statement that called a function that
        // writes persist as any write
        Ok(QueryResult::Rows { .. }) => {
            crate::rows_are_logged(sql) || engine.statement_ran_writing_call()
        }
        Ok(_) => true,
        // a DO or CALL that failed after a COMMIT keeps what it committed
        Err(_) => engine.routine_commits_kept().is_some(),
    }
}

/// [`log_wire_statement`] for a statement that ran with values bound to its
/// parameters. A record is read back without them, so what is logged
/// carries them: `bound` writes it, and is not asked for a statement the
/// log does not keep or keeps as its rows.
pub(crate) fn log_bound_statement(
    state: &ServerState,
    engine: &mut spg_engine::Engine,
    sql: &str,
    bound: impl FnOnce() -> std::io::Result<String>,
    result: &Result<QueryResult, EngineError>,
    conn_state: &crate::ConnState,
) -> std::io::Result<Logged> {
    let as_rows = engine.tx_row_redo(conn_state.tx_id) || engine.row_changes_pending();
    if as_rows || !is_logged(engine, sql, result) {
        return log_wire_statement(state, engine, sql, result, conn_state);
    }
    log_wire_statement(state, engine, &bound()?, result, conn_state)
}

/// The record of statement `sql` that `log_wire_statement` writes after
/// the rows; `prepared`, a split COMMIT whose transaction ends after it;
/// `writes`, see [`log_ran`].
pub(super) fn log_statement(
    state: &ServerState,
    engine: &mut spg_engine::Engine,
    sql: &str,
    result: &Result<QueryResult, EngineError>,
    conn_state: &crate::ConnState,
    (moved, edge, prepared, writes): (bool, crate::TxEdge, bool, bool),
) -> std::io::Result<Logged> {
    use std::sync::atomic::Ordering::Relaxed;
    let tx_id = conn_state.tx_id;
    let open_now = !prepared && engine.is_tx_open(tx_id);
    if state.wal.is_some() {
        // 9.2.0 — a logged transaction that is gone without its own
        // closing record (a failed COMMIT) is closed in the log now.
        let closes_itself = result.is_ok() && edge == crate::TxEdge::Closes;
        if conn_state.tx_logged.load(Relaxed) && !open_now && !closes_itself {
            log_abandoned_transaction(state, conn_state, engine)?;
        }
        // 9.2.0 — a transaction whose view froze with this statement
        // (REPEATABLE READ / SERIALIZABLE, at BEGIN or at SET TRANSACTION)
        // is logged from this point: it sees the data as of now, and
        // recovery has to open it at the same place in the log.
        if open_now && engine.tx_view_is_frozen(tx_id) {
            if edge == crate::TxEdge::Opens {
                conn_state.tx_unlogged.store(true, Relaxed);
            }
            flush_deferred_begin(state, engine, conn_state)?;
        }
    }
    let kept = is_logged(engine, sql, result) || (writes && result.is_ok());
    if !kept {
        if result.is_err() {
            crate::wal::log_failed_counters(state, engine, moved)?;
        }
        return Ok(Logged::default());
    }
    let modified_catalog = match result {
        Ok(QueryResult::CommandOk {
            modified_catalog, ..
        }) => *modified_catalog,
        _ => true,
    };
    // 9.2.0 — CREATE / ALTER / DROP SUBSCRIPTION start and stop a worker,
    // and only the native protocol ever asked for that: over this wire (and
    // MySQL's) the subscription was recorded and nothing streamed until the server restarted.
    let mut logged = Logged {
        flush_to: None,
        reconcile_subscriptions: modified_catalog && names_a_subscription(sql),
    };
    if state.wal.is_some() {
        // 9.0.5 — a transaction's first RECORD is what starts it.
        //
        // PostgreSQL assigns no transaction id and writes no WAL for a
        // transaction that never writes, so `BEGIN; SELECT …; COMMIT;`
        // costs it two round trips and no disk. SPG wrote both ends and
        // fsynced at the commit — 863 tps against PostgreSQL's 4,511 at
        // one client for that shape, with the whole difference coming
        // back when `synchronous_commit` was turned off. An ORM wraps
        // its reads in transactions, so that was every read.
        //
        // The `BEGIN` is held on the connection instead. It is written
        // by `flush_deferred_begin` when something finally has to be
        // logged; if the transaction ends without that happening,
        // neither end is written and there is no fsync.
        match edge {
            crate::TxEdge::Opens => {
                if !conn_state.tx_logged.load(Relaxed) {
                    conn_state.tx_unlogged.store(true, Relaxed);
                }
                // 9.2.0 (S1) — logged as the rows it commits.
                if result.is_ok() && open_now {
                    engine.begin_row_redo(tx_id);
                }
                return Ok(logged);
            }
            crate::TxEdge::Closes => {
                if conn_state.tx_unlogged.swap(false, Relaxed) {
                    // Nothing was logged between the two ends, so there
                    // is nothing to close — and nothing to fsync.
                    return Ok(logged);
                }
            }
            crate::TxEdge::Neither => {}
        }
        // r1055 (D29) — audit BEFORE the durable append, so an audit
        // failure means nothing persisted and the client's error tells the truth.
        if modified_catalog && state.audit_path.is_some() {
            crate::append_audit_pub(state, sql)?;
        }
        // 9.2.0 (S1) — a statement of a transaction logged as its rows
        // writes no record: its COMMIT logs the rows.
        if open_now && edge == crate::TxEdge::Neither && engine.tx_row_redo(tx_id) {
            return Ok(logged);
        }
        // 9.0.5 — this statement is the first thing the transaction
        // logs, so its `BEGIN` goes in front of it.
        flush_deferred_begin(state, engine, conn_state)?;
        // v7.37.15 (r172) / v7.39 (rounds 177, 304) — PG fsyncs only at
        // COMMIT points, and the witness is THIS connection's slot: a
        // statement that leaves it inside its own transaction is not a
        // durability point; the COMMIT pays once for the whole block.
        //
        // v7.39.2 — the dialect travels with the statement; see
        // `append_wal_dialect`. 9.2.0 — and so do its session and transaction; see `wal_session`.
        let closes_logged = edge == crate::TxEdge::Closes && conn_state.tx_logged.load(Relaxed);
        let mut records = crate::wal_session::session_records(
            state,
            conn_state.pid,
            Some(conn_state.tx_id),
            engine,
            open_now || closes_logged,
            sql,
        )?;
        if let Some((k, counters)) = engine.routine_commits_kept() {
            records.extend(crate::wal::encode_commit_limit(k, counters)?);
        }
        let end = crate::wal::write_wal_statement(state, &records, sql, engine.in_mysql_dialect())?;
        crate::wal_session::mark_logged(state, conn_state);
        // 9.2.0 — a transaction that logged only its BEGIN (a REPEATABLE
        // READ reader) made nothing durable, so its COMMIT does not fsync.
        let made_durable = !closes_logged || conn_state.tx_wrote.load(Relaxed);
        if open_now {
            conn_state.tx_wrote.store(true, Relaxed);
        } else {
            conn_state.tx_logged.store(false, Relaxed);
            conn_state.tx_wrote.store(false, Relaxed);
        }
        // the flusher wakes for a commit point that skipped its fsync, not
        // for every statement inside a transaction, whose COMMIT fsyncs
        let commit_point = !open_now && made_durable;
        if commit_point && crate::wal::engine_sync_commit(engine) {
            logged.flush_to = Some(end);
        } else if commit_point {
            state
                .async_commit_dirty
                .store(true, std::sync::atomic::Ordering::Release);
        }
    } else if modified_catalog && state.db_path.is_some() {
        // No-WAL mode: capture the current committed state.
        let bytes = engine.snapshot();
        if state.audit_path.is_some() {
            crate::append_audit_pub(state, sql)?;
        }
        if let Some(path) = state.db_path.as_deref() {
            crate::write_atomic(path, &bytes)?;
            crate::control::note_checkpoint(engine.control_counters());
        }
    } else if modified_catalog && state.audit_path.is_some() {
        // Audit-only server (no WAL, no db snapshot): nothing durable
        // to order against; the entry still lands.
        crate::append_audit_pub(state, sql)?;
    }
    Ok(logged)
}
