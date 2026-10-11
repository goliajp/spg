//! PL/pgSQL `DO` block execution. The top-level DO executor walks
//! a parsed PlPgSqlBlock, pre-resolves the subqueries embedded in its
//! expression slots, then drives the block through the shared
//! `triggers` interpreter. Split out of `lib.rs` (cut 22).

use alloc::string::{String, ToString};

use spg_storage::{StorageError, Value};

use crate::{CancelToken, Engine, EngineError, QueryResult, eval, triggers};

pub(crate) mod records;
mod routine;
mod subqueries;

pub(crate) use routine::{alias_key, alias_pairs, routine_label, set_local, with_arguments};

/// The callbacks a body run with the engine writable reaches it through.
pub(crate) struct LiveHooks<'h> {
    pub(crate) dts: Option<&'h str>,
    pub(crate) select_into: &'h triggers::SelectIntoResolver<'h>,
    pub(crate) for_query: &'h triggers::ForQueryResolver<'h>,
    pub(crate) notices: &'h triggers::NoticeSink,
    pub(crate) write: &'h triggers::WriteResolver<'h>,
    pub(crate) savepoint: &'h dyn Fn(triggers::BlockSavepoint),
    pub(crate) at: &'h core::cell::Cell<(u32, &'static str)>,
}

impl Engine {
    /// A DO block, or a procedure's body, run as one statement: its SQL
    /// goes through the regular execute path, and an error leaves nothing
    /// behind. `routine` is the name an error's CONTEXT line gives it.
    pub(crate) fn exec_do_block(
        &mut self,
        body: spg_sql::ast::PlPgSqlBlock,
        routine: &str,
    ) -> Result<QueryResult, EngineError> {
        // v7.16.2 — pre-resolve every subquery the body's expressions
        // reach; the interpreter's evaluator errors on unresolved ones.
        // Catches the mailrs idiom `IF EXISTS (SELECT 1 FROM
        // information_schema.columns WHERE …) THEN …`.
        let mut body = body;
        self.resolve_plpgsql_block_subqueries(&mut body, CancelToken::none())?;
        self.hold_named_sequences(&body.to_string());
        self.run_plpgsql_live(routine, |h| {
            triggers::execute_do_block_live(
                &body,
                h.dts,
                Some(h.select_into),
                Some(h.for_query),
                Some(h.notices),
                h.write,
                h.savepoint,
                Some(h.at),
            )
        })?;
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: self.catalog_change_is_committed(),
        })
    }

    /// Run a PL/pgSQL body with the engine writable, through `run`: its
    /// SQL goes through the regular execute path, and an error leaves
    /// nothing behind.
    pub(crate) fn run_plpgsql_live<R>(
        &mut self,
        routine: &str,
        run: impl FnOnce(&LiveHooks<'_>) -> Result<R, triggers::TriggerError>,
    ) -> Result<R, EngineError> {
        let dts = self
            .session_param("default_text_search_config")
            .map(String::from);
        // v7.16.2 — SELECT … INTO resolver. The walker calls
        // this synchronously when it hits a SelectInto stmt
        // so the IF / locals scope sees the result before the
        // next statement. Body walks for trigger paths (no
        // resolver) error loudly on SelectInto.
        // SAFETY: the closure shares this engine borrow with
        // the walker, but the walker only borrows for the
        // duration of `execute_do_block_top_level` and doesn't
        // reach back into the engine through any other path —
        // so the recursive `&mut` is sound. We use a `RefCell`
        // for interior mutability since the closure is
        // Fn-shaped.
        let engine_cell = core::cell::RefCell::new(&mut *self);
        let resolver_fn =
            |stmt: &spg_sql::ast::Statement| -> Result<Value<'static>, triggers::TriggerError> {
                let mut eng = engine_cell.borrow_mut();
                let r = eng
                    .execute_stmt_with_cancel(stmt.clone(), CancelToken::none())
                    .map_err(|e| triggers::TriggerError::EvalFailed {
                        function: "DO".into(),
                        cause: eval::EvalError::TypeMismatch {
                            detail: alloc::format!("SELECT … INTO failed: {e}"),
                        },
                    })?;
                match r {
                    QueryResult::Rows { rows, .. } => match rows.into_iter().next() {
                        Some(row) => Ok(row.values.into_iter().next().unwrap_or(Value::Null)),
                        None => Ok(Value::Null),
                    },
                    _ => Err(triggers::TriggerError::EvalFailed {
                        function: "DO".into(),
                        cause: eval::EvalError::TypeMismatch {
                            detail: "SELECT … INTO body must be a SELECT".into(),
                        },
                    }),
                }
            };
        // v7.37.20 (20.5) — FOR IN SELECT resolver: run the SELECT
        // once, return every row's values.
        let for_query_fn = |stmt: &spg_sql::ast::Statement| -> Result<
            (
                alloc::vec::Vec<alloc::string::String>,
                alloc::vec::Vec<alloc::vec::Vec<Value<'static>>>,
            ),
            triggers::TriggerError,
        > {
            let mut eng = engine_cell.borrow_mut();
            let r = eng
                .execute_stmt_with_cancel(stmt.clone(), CancelToken::none())
                .map_err(|e| triggers::TriggerError::EvalFailed {
                    function: "DO".into(),
                    cause: eval::EvalError::TypeMismatch {
                        detail: alloc::format!("FOR IN SELECT failed: {e}"),
                    },
                })?;
            match r {
                QueryResult::Rows { columns, rows } => Ok((
                    columns.iter().map(|c| c.name.clone()).collect(),
                    rows.into_iter().map(|r| r.values).collect(),
                )),
                _ => Err(triggers::TriggerError::EvalFailed {
                    function: "DO".into(),
                    cause: eval::EvalError::TypeMismatch {
                        detail: "FOR IN body must be a SELECT".into(),
                    },
                }),
            }
        };
        let raise_sink = triggers::NoticeSink::default();
        // 8.0.3 — writes run in place, so an `EXCEPTION` clause can catch
        // what they raise; see `triggers::execute_do_block_live`.
        //
        // The engine error a write failed with is kept beside the walk:
        // an error no handler caught leaves the DO with the SQLSTATE and
        // message the statement itself would have had, and a wait
        // (`LockWouldBlock`) reaches the host as a wait.
        let failed_with: core::cell::RefCell<Option<EngineError>> = core::cell::RefCell::new(None);
        let write_fn = |stmt: &spg_sql::ast::Statement| -> Result<(), triggers::TriggerError> {
            let mut eng = engine_cell.borrow_mut();
            match eng.execute_stmt_with_cancel(stmt.clone(), CancelToken::none()) {
                Ok(_) => Ok(()),
                Err(e) => {
                    let (sqlstate, message) = match &e {
                        EngineError::LockWouldBlock | EngineError::Cancelled => (
                            alloc::borrow::Cow::Borrowed(triggers::INTERNAL_WAIT_SQLSTATE),
                            alloc::format!("{e}"),
                        ),
                        other => {
                            // SQLERRM is the primary message alone, as PG's is.
                            let (code, full) = crate::sqlstate::error_to_wire(other);
                            let (main, _, _) = crate::sqlstate::split_detail_and_hint(&full);
                            let main = crate::sqlstate::without_table_suffix(&code, main);
                            (code, alloc::string::String::from(main))
                        }
                    };
                    *failed_with.borrow_mut() = Some(e);
                    Err(triggers::TriggerError::Sql {
                        function: "DO".into(),
                        sqlstate,
                        message,
                    })
                }
            }
        };
        // The block savepoint. The catalog is persistent, so the snapshot is
        // O(1), and putting it back puts the tables' redo buffers back with
        // it — the model `ROLLBACK TO SAVEPOINT` uses.
        let block_saved: core::cell::RefCell<Option<spg_storage::Catalog>> =
            core::cell::RefCell::new(None);
        let savepoint_fn = |step: triggers::BlockSavepoint| {
            let mut eng = engine_cell.borrow_mut();
            match step {
                triggers::BlockSavepoint::Take => {
                    *block_saved.borrow_mut() = Some(eng.active_catalog().clone());
                }
                triggers::BlockSavepoint::RollBack => {
                    if let Some(c) = block_saved.borrow_mut().take() {
                        *eng.active_catalog_mut() = c;
                    }
                    *failed_with.borrow_mut() = None;
                }
            }
        };
        // 8.0.3 — a DO is ONE statement, and a statement that fails leaves
        // nothing behind. See the CHANGELOG for the measurement: a body whose
        // second INSERT failed kept its first, in memory and not in the WAL.
        let before = engine_cell.borrow().active_catalog().clone();
        // 9.0.0 (A4b) — where the walker leaves the statement it is on,
        // so an error can end with PostgreSQL's `CONTEXT:  PL/pgSQL
        // function inline_code_block line N at <KIND>`.
        let at: core::cell::Cell<(u32, &'static str)> = core::cell::Cell::new((0, ""));
        let hooks = LiveHooks {
            dts: dts.as_deref(),
            select_into: &resolver_fn,
            for_query: &for_query_fn,
            notices: &raise_sink,
            write: &write_fn,
            savepoint: &savepoint_fn,
            at: &at,
        };
        let outcome = run(&hooks);
        // v7.39 (round 757, F31-B3) — deliver the body's RAISE messages
        // even when it errored afterwards (PG sends the notices raised
        // before the failure, then the error).
        engine_cell.borrow_mut().drain_raise_sink(raise_sink);
        let e = match outcome {
            Ok(r) => return Ok(r),
            Err(e) => e,
        };
        *engine_cell.borrow_mut().active_catalog_mut() = before;
        // PostgreSQL's CONTEXT line, from the statement the walker was on
        let (line, kind) = at.get();
        if line > 0 {
            engine_cell.borrow_mut().set_error_context(alloc::format!(
                "PL/pgSQL function {routine} line {line} at {kind}"
            ));
        }
        if let Some(engine_err) = failed_with.into_inner() {
            return Err(engine_err);
        }
        Err(match e {
            triggers::TriggerError::RaiseException {
                message, sqlstate, ..
            } => EngineError::Raised {
                // 9.0.0 — the block may name its own, through `SQLSTATE
                // '…'`, a condition name, or `USING ERRCODE`. P0001 is
                // PG's default for a `RAISE EXCEPTION` that names none.
                sqlstate: sqlstate.map_or(alloc::borrow::Cow::Borrowed("P0001"), Into::into),
                message,
            },
            triggers::TriggerError::Sql {
                sqlstate, message, ..
            } => EngineError::Raised { sqlstate, message },
            triggers::TriggerError::EvalFailed { cause, .. } => EngineError::Eval(cause),
            other => EngineError::Storage(StorageError::Corrupt(alloc::format!("DO: {other}"))),
        })
    }
}
