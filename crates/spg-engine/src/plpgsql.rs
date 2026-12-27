//! PL/pgSQL `DO` block execution. The top-level DO executor walks a parsed PlPgSqlBlock,
//! pre-resolves the subqueries embedded in its expression slots, then drives the block through the
//! shared `triggers` interpreter. Split out of `lib.rs` (cut 22).

use alloc::string::{String, ToString};

use spg_sql::ast::PlPgSqlDeclare;
use spg_storage::{StorageError, Value};

use crate::{Engine, EngineError, QueryResult, eval, triggers};

pub(crate) mod conflicts;
mod declared_collations;
pub(crate) mod detached;
pub(crate) mod errors;
pub(crate) mod labels;
pub(crate) mod records;
mod routine;
pub(crate) mod row_types;
pub(crate) mod types;
pub(crate) mod user_calls;

pub(crate) use routine::{
    alias_key, alias_pairs, call_block, out_params, out_row, out_value, routine_label, row_value,
    set_local, with_arguments, with_variables,
};
pub(crate) use row_types::{as_composite, row_type, row_type_name};

/// The local naming the database's collation, which a body's comparisons of text use.
pub(crate) const DB_COLLATION: &str = "\0db collation";

/// The local holding the running routine's oid, 0 for a DO block.
pub(crate) const ROUTINE_OID: &str = "\0routine oid";

/// The local holding how many triggers the body runs nested in: `pg_trigger_depth()`.
pub(crate) const TRIGGER_DEPTH: &str = "\0trigger depth";

/// The local holding the session's time zone, which a body's timestamptz
/// values are read and written in.
pub(crate) const TIME_ZONE: &str = "\0timezone";

/// `body` with what it needs of the catalog declared first: the database's
/// collation, the oid of the `routine` it is the body of, the fields of the
/// composite types it names, the user functions it calls by a built-in's
/// name, and the OUT parameters of what it CALLs.
pub(crate) fn with_catalog_facts(
    cat: &spg_storage::Catalog,
    routine: Option<&spg_storage::FunctionDef>,
    zone: Option<&str>,
    body: &mut spg_sql::ast::PlPgSqlBlock,
) {
    use spg_sql::ast::{Expr, FunctionArgType, Literal};
    let hidden_text = |name: &str, value: String| PlPgSqlDeclare {
        name: String::from(name),
        ty: FunctionArgType::Raw("text".into()),
        default: Some(Expr::Literal(Literal::String(value))),
        constant: false,
        not_null: false,
        collation: None,
        line: 0,
        default_text: None,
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
    hidden.extend(user_calls::declared(cat, body));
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
        let depth = self.trigger_depth();
        body.declarations.insert(
            0,
            PlPgSqlDeclare {
                name: String::from(TRIGGER_DEPTH),
                ty: spg_sql::ast::FunctionArgType::Raw("integer".into()),
                default: Some(spg_sql::ast::Expr::Literal(spg_sql::ast::Literal::Integer(
                    depth.into(),
                ))),
                constant: false,
                not_null: false,
                collation: None,
                line: 0,
                default_text: None,
            },
        );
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
    /// [`user_calls::declared`] over the engine's catalog
    pub(crate) user_calls: &'h dyn Fn(&spg_sql::ast::PlPgSqlBlock) -> Option<PlPgSqlDeclare>,
    /// the built-in type names the session's path shadows, for a trigger body
    pub(crate) types: &'h [(alloc::string::String, alloc::string::String)],
}

impl Engine {
    /// A DO block, or a procedure's body, run as one statement: its SQL goes through the
    /// regular execute path, and an error leaves nothing behind. `routine` names it in CONTEXT;
    /// `stored` is as in [`Self::run_plpgsql_live`].
    pub(crate) fn exec_do_block(
        &mut self,
        mut body: spg_sql::ast::PlPgSqlBlock,
        source: triggers::moved_path::Source<'_>,
        (routine, stored): (&str, Option<bool>),
    ) -> Result<QueryResult, EngineError> {
        let _stored = stored.map(crate::replay_mode::running_stored);
        self.resolve_declared_collations(&body)?;
        self.hold_named_sequences(&body.to_string());
        self.with_session_facts(None, &mut body);
        self.run_plpgsql_live((routine, false, stored), |h| {
            h.trace.reads(source, &body);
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
    /// SQL goes through the regular execute path, and an error leaves nothing behind.
    /// `stored` says whether a release before 9.2.0 stored the body. It is `None` for a DO
    /// block, which no release stores: one a client sends reads as the client's, and one a
    /// routine runs as that routine's text does.
    pub(crate) fn run_plpgsql_live<R>(
        &mut self,
        (routine, atomic, stored): (&str, bool, Option<bool>),
        run: impl FnOnce(&LiveHooks<'_>) -> Result<R, triggers::TriggerError>,
    ) -> Result<R, EngineError> {
        let _stored = stored.map(crate::replay_mode::running_stored);
        let dts = self
            .session_param("default_text_search_config")
            .map(String::from);
        // the walker reaches the engine through the resolvers alone, which
        // are `Fn` and so share it in a `RefCell`
        let engine_cell = core::cell::RefCell::new(&mut *self);
        let find =
            |s: &_, v: &conflicts::IsVariable<'_>| engine_cell.borrow().variable_conflict(s, v);
        let types_now = || engine_cell.borrow().body_types_now();
        let generation = || engine_cell.borrow().sess().type_path.generation;
        let types = types_now();
        let follow = triggers::moved_path::Follow::new(types.clone(), &types_now, &generation);
        if stored == Some(true) {
            follow.keep_names();
        }
        let refuse = |s: &_, calls: usize| engine_cell.borrow().refuse_executed_position(s, calls);
        let trace = triggers::Trace {
            follow: Some(&follow),
            two_positions: Some(&refuse),
            ..triggers::Trace::checked(routine, &find)
        };
        // the engine error a statement failed with: an error no handler
        // caught leaves the DO with the SQLSTATE and message the statement
        // itself would have had, and a wait (`LockWouldBlock`) reaches the host as a wait
        let failed_with: core::cell::RefCell<Option<EngineError>> = core::cell::RefCell::new(None);
        let failed = |e: EngineError| {
            let out = errors::sql_error("DO", &e);
            *failed_with.borrow_mut() = Some(e);
            out
        };
        let raise_sink = triggers::NoticeSink::default();
        // what the body raised so far comes before what a statement raises
        let engine = || {
            let mut eng = engine_cell.borrow_mut();
            eng.queue_raised(raise_sink.take());
            eng
        };
        let resolver_fn =
            |stmt: &spg_sql::ast::Statement| -> Result<Value<'static>, triggers::TriggerError> {
                let mut eng = engine();
                eng.refuse_duplicate_names_in_body(stmt).map_err(failed)?;
                let r = eng
                    .execute_inside(stmt.clone(), crate::stmt_deadline::token())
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
        // a query's columns and every row of it, for FOR … IN and the INTOs
        let for_query_fn = |stmt: &spg_sql::ast::Statement| -> Result<
            (
                alloc::vec::Vec<alloc::string::String>,
                alloc::vec::Vec<alloc::vec::Vec<Value<'static>>>,
            ),
            triggers::TriggerError,
        > {
            let mut eng = engine();
            eng.refuse_duplicate_names_in_body(stmt).map_err(failed)?;
            let r = eng
                .execute_inside(stmt.clone(), crate::stmt_deadline::token())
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
        // writes run in place, so an `EXCEPTION` clause can catch what they raise
        let write_fn = |stmt: &spg_sql::ast::Statement| -> Result<(), triggers::TriggerError> {
            let mut eng = engine();
            eng.refuse_duplicate_names_in_body(stmt).map_err(failed)?;
            let r = eng.execute_inside(stmt.clone(), crate::stmt_deadline::token());
            let rows = match r.map_err(failed)? {
                QueryResult::CommandOk { affected, .. } => affected,
                QueryResult::Rows { rows, .. } => rows.len(),
            };
            trace.rows.set(rows as u64);
            Ok(())
        };
        // The savepoints of the blocks being run, innermost last; putting one
        // back puts the tables' redo buffers back with it
        let block_saved = core::cell::RefCell::new(alloc::vec::Vec::new());
        let outer = engine_cell.borrow().sess().routine_tx.protected_depth;
        let savepoint_fn = |step: triggers::BlockSavepoint| {
            let mut eng = engine_cell.borrow_mut();
            match step {
                triggers::BlockSavepoint::Take => {
                    block_saved.borrow_mut().push(eng.block_mark());
                }
                triggers::BlockSavepoint::RollBack => {
                    if let Some(saved) = block_saved.borrow_mut().pop() {
                        eng.undo_statement(saved);
                    }
                    *failed_with.borrow_mut() = None;
                }
                triggers::BlockSavepoint::Release => {
                    if let Some(saved) = block_saved.borrow_mut().pop() {
                        eng.release_block(&saved);
                    }
                }
            }
            eng.sess_mut().routine_tx.protected_depth = outer + block_saved.borrow().len() as u32;
        };
        // 8.0.3 — a DO is ONE statement, and a statement that fails leaves nothing behind
        let before = engine_cell.borrow().statement_mark();
        let hooks = LiveHooks {
            dts: dts.as_deref(),
            select_into: &resolver_fn,
            for_query: &for_query_fn,
            notices: &raise_sink,
            write: &write_fn,
            savepoint: &savepoint_fn,
            trace: &trace,
            user_calls: &|b| user_calls::declared(engine_cell.borrow().active_catalog(), b),
            types: &types,
        };
        engine_cell.borrow_mut().routine_entered(atomic, 1);
        let outcome = crate::unread::outer_checked::own(|| run(&hooks));
        engine_cell.borrow_mut().routine_entered(atomic, -1);
        engine_cell.borrow_mut().close_routine_cursors();
        // the notices the body raised come before its error, as PG sends them
        engine_cell.borrow_mut().drain_raise_sink(raise_sink);
        let e = match outcome {
            Ok(r) => return Ok(r),
            Err(e) => e,
        };
        engine_cell.borrow_mut().undo_statement(before);
        // PostgreSQL's CONTEXT line, from the statement the walker was on
        if trace.at.get().0 > 0 {
            // an error PG reports as QUERY has no line quoting the statement
            let code = match failed_with.borrow().as_ref() {
                Some(f) => crate::sqlstate::error_to_wire(f).0,
                None => triggers::error_state(&e),
            };
            let analysis =
                errors::quoted_as_query(&code, trace.at.get().1) || errors::query_of(&e).is_some();
            if analysis {
                *trace.text.borrow_mut() = None;
            }
            let inner = errors::inner_context(&e);
            let own = trace.context();
            let all = inner.map_or_else(|| own.clone(), |c| alloc::format!("{c}\n{own}"));
            engine_cell.borrow_mut().set_error_context(all);
        }
        if let Some(engine_err) = failed_with.into_inner() {
            return Err(match errors::query_of(&e) {
                Some(query) => {
                    let (sqlstate, message) = crate::sqlstate::error_to_wire(&engine_err);
                    EngineError::Raised {
                        sqlstate,
                        message: message + query,
                    }
                }
                None => engine_err,
            });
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
