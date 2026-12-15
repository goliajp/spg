use spg_engine::{Engine, QueryResult};

use crate::{ServerState, pubsub};

use super::{
    encode_commit_limit, encode_wal_auto_commit_sql_metrics, encode_wal_auto_commit_sql_mysql,
    encode_wal_volatile_inputs, engine_sync_commit, log_failed_counters, queued_task_is_logged,
    undo_unsynced_group, wal_flush_to, write_wal_group,
};

/// 9.2.0 — an autocommit write, run on the calling connection's own
/// engine handle: executed and logged in one write section, then made durable outside it.
///
/// Until 9.2.0 one group-commit leader ran every queued connection's
/// statement on the one engine, switching the engine's current session per
/// task. Sessions now live in their connections' handles, so each
/// connection runs its own statement. Commits still share their fsyncs —
/// `wal_flush_to` lets one flush stand for every record written before it
/// — and a failure is still answered for this statement alone: an audit or
/// WAL append that fails restores the catalog as it was before the
/// statement, which nothing else can have run on inside the section, and a
/// failed flush goes back through `undo_unsynced_group`.
///
/// Returns the statement's result, the durability outcome, whether it was
/// audited, and whether it was logged at all.
pub(crate) fn run_autocommit(
    state: &ServerState,
    tagged: bool,
    sql: &str,
    cancel_flag: &std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> (
    Result<QueryResult, spg_engine::EngineError>,
    std::io::Result<()>,
    bool,
    bool,
) {
    // 9.2.0 (N3) — a statement that writes only rows a log reader can name
    // runs in a row section: next to readers, and to writers of other
    // tables. The engine sends back one that turns out to need the whole
    // database (a DDL landed in between), and it runs again alone. A
    // statement that does not parse runs in a write section and reports its own error there.
    let targets = if tagged && state.wal.is_some() {
        crate::handles::read(state)
            .ok()
            .and_then(|mut e| e.row_section_targets(sql).ok().flatten())
    } else {
        None
    };
    if let Some(tables) = targets {
        let outcome = run_autocommit_in(state, tagged, sql, cancel_flag, Some(tables));
        if !matches!(outcome.0, Err(spg_engine::EngineError::NeedsWriteSection)) {
            return outcome;
        }
    }
    run_autocommit_in(state, tagged, sql, cancel_flag, None)
}

/// [`run_autocommit`] in a row section over `rows`, or alone.
fn run_autocommit_in(
    state: &ServerState,
    tagged: bool,
    sql: &str,
    cancel_flag: &std::sync::Arc<std::sync::atomic::AtomicBool>,
    rows: Option<Vec<String>>,
) -> (
    Result<QueryResult, spg_engine::EngineError>,
    std::io::Result<()>,
    bool,
    bool,
) {
    let audits = state.audit_path.is_some();
    let (written, undo, (result, failed), sync_commit, session) = {
        let section = match rows {
            Some(tables) => crate::handles::rows(state, tables),
            None => crate::handles::write(state),
        };
        let Ok(mut engine) = section else {
            unreachable!("a section is never poisoned");
        };
        let session = engine.current_session();
        let sync_commit = engine_sync_commit(&engine);
        let mysql = engine.in_mysql_dialect();
        let _clock = engine.begin_statement();
        let volatiles = engine.statement_volatiles();
        // What the statement's text record says about its session is read
        // before it runs (a `SET` it makes must not describe it); the text
        // itself is only encoded if it is the record — 9.2.0 (S2) logs a
        // statement that writes nameable rows as the rows.
        let prefix = if tagged {
            crate::wal_session::session_records(state, session, None, &engine, false, sql)
        } else {
            Ok(Vec::new())
        };
        let prefix = match prefix {
            Ok(p) => p,
            Err(e) => {
                return (
                    Err(spg_engine::EngineError::Unsupported(format!(
                        "WAL encode failed: {e}"
                    ))),
                    Err(e),
                    false,
                    false,
                );
            }
        };
        let text_record = |prefix: Vec<u8>| -> std::io::Result<Vec<u8>> {
            let body = if mysql {
                encode_wal_auto_commit_sql_mysql(sql, &state.metrics)?
            } else {
                encode_wal_auto_commit_sql_metrics(sql, &state.metrics)?
            };
            let mut framed = prefix;
            framed.extend_from_slice(&super::encode_session_reads()?);
            framed.extend_from_slice(&encode_wal_volatile_inputs(
                volatiles,
                &spg_engine::statement_wall_readings(),
            )?);
            framed.extend_from_slice(&body);
            Ok(framed)
        };
        let tx_id = engine.alloc_tx_id();
        // 9.2.0 (S2) — a statement that writes only rows a log reader can
        // name is logged as those rows.
        if tagged {
            engine.request_row_redo();
        }
        engine.request_split_commit();
        let exec = engine.execute_in_with_cancel(
            sql,
            tx_id,
            spg_engine::CancelToken::from_flag(cancel_flag),
        );
        // a DO or CALL that failed after a COMMIT keeps what it committed, logged as far
        let kept =
            (exec.as_ref().err().and(engine.routine_commits_kept())).map(|(k, c)| (k, c.to_vec()));
        let moved = engine.take_counters_moved();
        // rows a call that writes answered persist as any write
        let logged = queued_task_is_logged(sql, &exec)
            || (exec.is_ok() && engine.statement_ran_writing_call());
        if kept.is_none() && !logged {
            let counters = log_failed_counters(state, &engine, moved && exec.is_err());
            return (exec, counters, false, false);
        }
        let (result, failed) = match exec {
            Ok(r) => (r, None),
            Err(e) => (
                QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: true,
                },
                Some(e),
            ),
        };
        // 9.2.0 (N1) — how to take the statement back if its record cannot
        // be written or made durable; the engine kept it (its version, or
        // the database from before it) instead of this copying the whole
        // database ahead of every statement.
        let mut undo = engine.take_statement_undo();
        let rows = engine
            .take_committed_row_changes()
            .filter(|rows| !rows.is_empty())
            .map(|rows| {
                crate::wal_session::encode_rows_as_transaction(state, session, &engine, &rows)
            });
        let record = match rows {
            Some(bytes) => bytes,
            None => (kept.as_ref())
                .map_or(Ok(Vec::new()), |(k, c)| encode_commit_limit(*k, c))
                .and_then(|limit| {
                    let mut prefix = prefix;
                    prefix.extend(limit);
                    text_record(prefix)
                }),
        };
        let written = match record {
            Ok(bytes) => audit_and_write_one(state, &mut engine, sql, &result, &bytes, &mut undo),
            Err(e) => {
                if let Some(u) = undo.take() {
                    engine.apply_statement_undo(u);
                }
                Err(e)
            }
        };
        // A concurrent SERIALIZABLE transaction may depend on this statement. Publish
        // its dependencies before releasing the write section, once its commit is final.
        let written = match written {
            Ok(range) if sync_commit && engine.implicit_dependencies_pending() => {
                match wal_flush_to(state, range.end) {
                    Ok(()) => Ok(range),
                    Err(e) => {
                        undo_unsynced_group(
                            state,
                            &mut engine,
                            range.start,
                            range.end,
                            undo.take(),
                        );
                        Err(e)
                    }
                }
            }
            outcome => outcome,
        };
        engine.finish_implicit_dependencies(written.is_ok());
        if written.is_ok()
            && tagged
            && let Ok(mut here) = state.wal_sessions_here.lock()
        {
            here.insert(session);
        }
        (written, undo, (result, failed), sync_commit, session)
    }; // write section left here

    let outcome: std::io::Result<()> = match written {
        Ok(range) if sync_commit => match wal_flush_to(state, range.end) {
            Ok(()) => Ok(()),
            Err(e) => {
                if let Ok(mut engine) = crate::handles::write(state) {
                    undo_unsynced_group(state, &mut engine, range.start, range.end, undo);
                    if tagged && let Ok(mut here) = state.wal_sessions_here.lock() {
                        here.remove(&session);
                    }
                }
                Err(e)
            }
        },
        Ok(_) => {
            state
                .async_commit_dirty
                .store(true, std::sync::atomic::Ordering::Release);
            Ok(())
        }
        Err(e) => Err(e),
    };
    if outcome.is_ok() {
        pubsub::publish_sql(sql);
    }
    (failed.map_or(Ok(result), Err), outcome, audits, true)
}

/// The statement's audit entry, then its WAL record, inside the write
/// section it ran in. On a failure of either the statement is taken back
/// by `undo` and the client is told nothing happened.
///
/// r1055 (D29) — ack ⇒ durable AND audited; error ⇒ NO effect. The audit
/// entry lands BEFORE any WAL byte, so an audit failure leaves the WAL
/// untouched and the client's error truthfully means "nothing happened".
fn audit_and_write_one(
    state: &ServerState,
    engine: &mut Engine,
    sql: &str,
    result: &QueryResult,
    wal_bytes: &[u8],
    undo: &mut Option<spg_engine::StatementUndo>,
) -> std::io::Result<std::ops::Range<u64>> {
    let mut take_back = |engine: &mut Engine| {
        if let Some(u) = undo.take() {
            engine.apply_statement_undo(u);
        }
    };
    if state.audit_path.is_some()
        && matches!(
            result,
            QueryResult::CommandOk {
                modified_catalog: true,
                ..
            }
        )
        && let Err(e) = crate::append_audit_pub(state, sql)
    {
        take_back(engine);
        return Err(e);
    }
    match write_wal_group(state, &[wal_bytes.to_vec()]) {
        Ok(range) => Ok(range),
        Err(e) => {
            take_back(engine);
            if state.audit_path.is_some() {
                let _ = crate::append_audit_pub(
                    state,
                    "-- spg: audit annul — preceding statement rolled back (WAL append failure)",
                ); // best-effort: a broken audit device may not take it either
            }
            Err(e)
        }
    }
}
