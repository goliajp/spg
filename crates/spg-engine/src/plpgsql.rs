//! PL/pgSQL `DO` block execution. The top-level DO executor walks
//! a parsed PlPgSqlBlock, pre-resolves the subqueries embedded in its
//! expression slots, then drives the block through the shared
//! `triggers` interpreter. Split out of `lib.rs` (cut 22).

use alloc::string::{String, ToString};

use spg_storage::{StorageError, Value};

use crate::{CancelToken, Engine, EngineError, QueryResult, eval, triggers};

pub(crate) mod errors;
pub(crate) mod labels;
pub(crate) mod records;
mod routine;
mod row_types;
pub(crate) mod types;

pub(crate) use routine::{
    alias_key, alias_pairs, out_params, out_value, routine_label, row_value, set_local,
    with_arguments,
};
pub(crate) use row_types::{as_composite, row_type, row_type_name};

/// The local naming the database's collation, which a body's comparisons
/// of text use.
pub(crate) const DB_COLLATION: &str = "\0db collation";

/// The local holding the running routine's oid, 0 for a DO block.
pub(crate) const ROUTINE_OID: &str = "\0routine oid";

/// The local holding the session's time zone, which a body's timestamptz
/// values are read and written in.
pub(crate) const TIME_ZONE: &str = "\0timezone";

/// `body` with what it needs of the catalog declared first: the database's
/// collation, the oid of the `routine` it is the body of, the fields of the
/// composite types it names, and the OUT parameters of what it CALLs.
pub(crate) fn with_catalog_facts(
    cat: &spg_storage::Catalog,
    routine: Option<&spg_storage::FunctionDef>,
    zone: Option<&str>,
    body: &mut spg_sql::ast::PlPgSqlBlock,
) {
    use spg_sql::ast::{Expr, FunctionArgType, Literal, PlPgSqlDeclare};
    let hidden_text = |name: &str, value: String| PlPgSqlDeclare {
        name: String::from(name),
        ty: FunctionArgType::Raw("text".into()),
        default: Some(Expr::Literal(Literal::String(value))),
        constant: false,
        not_null: false,
        collation: None,
    };
    let oid = routine.and_then(|def| {
        let mine = |(_, d): &(&String, &spg_storage::FunctionDef)| {
            d.name == def.name && d.args_repr == def.args_repr
        };
        let (key, _) = cat.functions().iter().find(mine)?;
        Some(crate::system_catalog::function_oid_of_key(cat, key))
    });
    let mut hidden = alloc::vec![
        hidden_text(DB_COLLATION, cat.db_collation().into()),
        hidden_text(ROUTINE_OID, alloc::format!("{}", oid.unwrap_or(0))),
    ];
    hidden.extend(zone.map(|z| hidden_text(TIME_ZONE, String::from(z))));
    hidden.extend(row_types::composite_types(cat, body));
    hidden.extend(crate::procedure::call_slot_decls(cat, body));
    body.declarations.splice(0..0, hidden);
}

impl Engine {
    /// [`with_catalog_facts`] from this session: its catalog and time zone.
    pub(crate) fn with_session_facts(
        &self,
        routine: Option<&spg_storage::FunctionDef>,
        body: &mut spg_sql::ast::PlPgSqlBlock,
    ) {
        let zone = self.session_param("timezone");
        with_catalog_facts(self.active_catalog(), routine, zone, body);
    }
}

/// The callbacks a body run with the engine writable reaches it through.
pub(crate) struct LiveHooks<'h> {
    pub(crate) dts: Option<&'h str>,
    pub(crate) select_into: &'h triggers::SelectIntoResolver<'h>,
    pub(crate) for_query: &'h triggers::ForQueryResolver<'h>,
    pub(crate) notices: &'h triggers::NoticeSink,
    pub(crate) write: &'h triggers::WriteResolver<'h>,
    pub(crate) savepoint: &'h dyn Fn(triggers::BlockSavepoint),
    pub(crate) trace: &'h triggers::Trace<'h>,
}

impl Engine {
    /// A DO block, or a procedure's body, run as one statement: its SQL
    /// goes through the regular execute path, and an error leaves nothing
    /// behind. `routine` is the name an error's CONTEXT line gives it.
    pub(crate) fn exec_do_block(
        &mut self,
        mut body: spg_sql::ast::PlPgSqlBlock,
        routine: &str,
    ) -> Result<QueryResult, EngineError> {
        self.hold_named_sequences(&body.to_string());
        self.with_session_facts(None, &mut body);
        self.run_plpgsql_live(routine, |h| {
            triggers::execute_do_block_live(
                &body,
                h.dts,
                Some(h.select_into),
                Some(h.for_query),
                Some(h.notices),
                h.write,
                h.savepoint,
                Some(h.trace),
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
        let trace = triggers::Trace::new(routine);
        // the engine error a statement failed with: an error no handler
        // caught leaves the DO with the SQLSTATE and message the statement
        // itself would have had, and a wait (`LockWouldBlock`) reaches the
        // host as a wait
        let failed_with: core::cell::RefCell<Option<EngineError>> = core::cell::RefCell::new(None);
        let failed = |e: EngineError| {
            let out = errors::sql_error("DO", &e);
            *failed_with.borrow_mut() = Some(e);
            out
        };
        let resolver_fn =
            |stmt: &spg_sql::ast::Statement| -> Result<Value<'static>, triggers::TriggerError> {
                let mut eng = engine_cell.borrow_mut();
                let r = eng
                    .execute_stmt_with_cancel(stmt.clone(), CancelToken::none())
                    .map_err(failed)?;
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
                .map_err(failed)?;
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
        let write_fn = |stmt: &spg_sql::ast::Statement| -> Result<(), triggers::TriggerError> {
            let mut eng = engine_cell.borrow_mut();
            let r = eng.execute_stmt_with_cancel(stmt.clone(), CancelToken::none());
            let rows = match r.map_err(failed)? {
                QueryResult::CommandOk { affected, .. } => affected,
                QueryResult::Rows { rows, .. } => rows.len(),
            };
            trace.rows.set(rows as u64);
            Ok(())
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
        let hooks = LiveHooks {
            dts: dts.as_deref(),
            select_into: &resolver_fn,
            for_query: &for_query_fn,
            notices: &raise_sink,
            write: &write_fn,
            savepoint: &savepoint_fn,
            trace: &trace,
        };
        engine_cell.borrow_mut().sess_mut().routine_depth += 1;
        let outcome = run(&hooks);
        engine_cell.borrow_mut().sess_mut().routine_depth -= 1;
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
        if trace.at.get().0 > 0 {
            // an error of analysing the statement (class 42: a relation that
            // does not exist) PG quotes as QUERY, not as the first line
            // and a literal that does not read as an assignment's type is
            // a parse error there too
            let code = |e: &EngineError| crate::sqlstate::error_to_wire(e).0;
            let parsed = matches!(&e, triggers::TriggerError::EvalFailed { cause, .. }
                if code(&EngineError::Eval(cause.clone())) == "22P02")
                && trace.at.get().1 == "assignment";
            let analysis = parsed
                || failed_with
                    .borrow()
                    .as_ref()
                    .is_some_and(|e| code(e).starts_with("42"));
            if analysis {
                *trace.text.borrow_mut() = None;
            }
            engine_cell.borrow_mut().set_error_context(trace.context());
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
