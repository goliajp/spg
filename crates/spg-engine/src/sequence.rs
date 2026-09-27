//! Sequence-call resolution split out of `lib.rs` (lib.rs split 9 —
//! first cut into the execution-core `impl Engine`). Pre-resolves
//! `nextval` / `currval` / `setval` (and the serial-implicit sequences)
//! inside a statement's expression slots before the row loop runs:
//! `pre_resolve_sequence_calls_in_statement` walks per-statement-kind,
//! `resolve_sequence_calls_in_expr` rewrites each FunctionCall node,
//! `eval_sequence_call` advances the sequence, and
//! `ensure_implicit_sequence` lazily materialises a BIGSERIAL's backing
//! sequence. Whole `impl Engine` methods moved verbatim; the execute
//! path drives `pre_resolve_*`, `dml.rs` drives `resolve_sequence_calls_in_expr`,
//! and `ddl.rs` drives `ensure_implicit_sequence`.

use alloc::string::{String, ToString};

use spg_sql::ast::{Expr, Statement};
use spg_storage::Value;

use crate::{Engine, EngineError, value_to_literal};

/// v7.39 (round 417) — MySQL advisory-lock names are arbitrary strings;
/// SPG's shared advisory registry is keyed by i64. Fold the name via
/// FNV-1a-64 (canonical spec, no seed, deterministic across runs) and
/// bit-cast to i64. Collisions are cryptographically negligible for the
/// practical namespace an app touches.
fn mysql_lock_key(name: &str) -> i64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325; // FNV_OFFSET_BASIS
    for &b in name.as_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3); // FNV_PRIME
    }
    h as i64
}

/// v7.39 (round 498) — the function names that must reach the `&mut`
/// executor, as lowercase byte needles including the opening paren.
///
/// The server's read fast path runs `SELECT` through a `&self` executor,
/// which cannot fire the statement-level pre-pass below — so every
/// state-changing function has to be recognised from the SQL text before
/// routing. That list used to live in `pgwire.rs` and was maintained by
/// hand, so it drifted: it carried the sequence family and `set_config`,
/// but not the advisory locks (round 279), the large objects (round 287)
/// or MySQL's lock family (round 417).
///
/// The measured consequence, over the wire against PG18 (`iso_session`):
/// `pg_try_advisory_lock(4981)` answered TRUE on two different
/// connections at once, and a session could "unlock" a lock it never
/// took — the calls never reached the registry and fell through to a stub
/// that answers true unconditionally. Advisory locks get used as mutexes,
/// so that is mutual exclusion silently not happening. `lastval()`
/// answered nothing at all for the same reason.
///
/// It lives HERE, next to the pre-pass that handles these families, so
/// adding one has a single obvious place to register it.
pub const MUTATING_CALL_NEEDLES: &[&[u8]] = &[
    // Sequences. `currval` / `lastval` do not mutate, but they read
    // session state the `&self` executor cannot see.
    b"nextval(",
    b"setval(",
    b"currval(",
    b"lastval(",
    // Session GUC store.
    b"set_config(",
    // 9.0.0 — pg_trgm's `set_limit` writes the same store, and
    // `show_limit` has to fold in the SAME pass so it sees the instant
    // PostgreSQL shows it. Left out, `SELECT set_limit(0.66)` took the
    // read-only fast path, the pass never ran, and the write was lost:
    // the next `SELECT show_limit()` answered 0.3. It only worked when
    // psql happened to send the statement in a multi-statement string.
    b"set_limit(",
    b"show_limit(",
    // v7.40.12 — the sleep family. `pg_sleep` does not mutate, but the
    // `&self` executor cannot record the request the host has to serve,
    // and this list is what routes a call to the pass that can.
    b"pg_sleep(",
    b"pg_sleep_for(",
    b"pg_sleep_until(",
    // Advisory locks — round 279's registry, keyed by session.
    b"pg_advisory_lock(",
    b"pg_advisory_xact_lock(",
    b"pg_advisory_lock_shared(",
    b"pg_advisory_xact_lock_shared(",
    b"pg_try_advisory_lock(",
    b"pg_try_advisory_xact_lock(",
    b"pg_try_advisory_lock_shared(",
    b"pg_try_advisory_xact_lock_shared(",
    b"pg_advisory_unlock(",
    b"pg_advisory_unlock_shared(",
    b"pg_advisory_unlock_all(",
    // MySQL's spelling of the same registry — round 417.
    b"get_lock(",
    b"release_lock(",
    b"release_all_locks(",
    b"is_free_lock(",
    b"is_used_lock(",
    // Large objects — round 287. `lo_get` is read-only but resolves with
    // the family.
    b"lo_from_bytea(",
    b"lo_get(",
    b"lo_put(",
    b"lo_unlink(",
    b"lo_create(",
    b"lo_creat(",
    b"lo_open(",
    b"loread(",
    b"lowrite(",
    b"lo_lseek(",
    b"lo_lseek64(",
    b"lo_tell(",
    b"lo_tell64(",
    b"lo_close(",
    b"lo_truncate(",
    b"lo_truncate64(",
    // Replication slots — round 550. They make and unmake a catalog
    // record, so they need `&mut` the way the large-object family does.
    b"pg_create_physical_replication_slot(",
    b"pg_create_logical_replication_slot(",
    b"pg_drop_replication_slot(",
];

/// 9.2.0 — the calls among [`MUTATING_CALL_NEEDLES`] whose effect has to
/// survive a crash or reach a copy of the log: a sequence's position, a
/// session setting, a large object (its descriptors too — a `lowrite`
/// replays only after its `lo_open`), a replication slot. A statement
/// calling one is logged even when it answers rows. It was not, since a
/// `SELECT` answers rows: after a crash `nextval` handed out 1 again
/// where it had handed out 1, 2 and 3, and a `set_config('search_path',
/// …)` was gone, so the session's later writes recovered into another
/// schema. Advisory locks, `pg_sleep` and `currval` are not in it:
/// nothing of theirs outlives the session or is data.
pub const LOGGED_CALL_NEEDLES: &[&[u8]] = &[
    b"nextval(",
    b"setval(",
    b"set_config(",
    b"set_limit(",
    b"lo_from_bytea(",
    b"lo_put(",
    b"lo_unlink(",
    b"lo_create(",
    b"lo_creat(",
    b"lo_open(",
    b"lowrite(",
    b"lo_lseek(",
    b"lo_lseek64(",
    b"lo_close(",
    b"lo_truncate(",
    b"lo_truncate64(",
    b"pg_create_physical_replication_slot(",
    b"pg_create_logical_replication_slot(",
    b"pg_drop_replication_slot(",
];

impl Engine {
    /// v7.17.0 Phase 1.1 — resolve the state-changing calls of a
    /// statement before it runs; see `stmt_sequences` for `nextval`.
    pub(crate) fn pre_resolve_sequence_calls_in_statement(
        &mut self,
        stmt: &mut Statement,
    ) -> Result<(), EngineError> {
        self.mark_sequence_draws(stmt)?;
        match stmt {
            Statement::Select(s) => self.pre_resolve_sequence_calls_in_select(s),
            Statement::Insert(s) => {
                for tuple in &mut s.rows {
                    for cell in tuple.iter_mut() {
                        self.resolve_sequence_calls_in_expr(cell)?;
                    }
                }
                Ok(())
            }
            Statement::Update(s) => {
                for (_col, expr) in &mut s.assignments {
                    self.resolve_sequence_calls_in_expr(expr)?;
                }
                if let Some(w) = &mut s.where_ {
                    self.resolve_sequence_calls_in_expr(w)?;
                }
                Ok(())
            }
            Statement::Delete(s) => {
                if let Some(w) = &mut s.where_ {
                    self.resolve_sequence_calls_in_expr(w)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn pre_resolve_sequence_calls_in_select(
        &mut self,
        s: &mut spg_sql::ast::SelectStatement,
    ) -> Result<(), EngineError> {
        for item in &mut s.items {
            match item {
                spg_sql::ast::SelectItem::Expr { expr, alias } => {
                    // v7.38.19 — name the column BEFORE the rewrite, or the
                    // name goes with the node.
                    //
                    // This pass replaces a `nextval(...)` / `setval(...)` /
                    // `pg_advisory_lock(...)` / `lo_*(...)` call with the
                    // literal it evaluated to, and a literal has no name to
                    // figure out. So `SELECT nextval('s')` came back as
                    // `?column?` where PostgreSQL says `nextval` -- measured
                    // on PG 18.4 across the family. An ORM or a driver that
                    // reads column names got `?column?` for every one of
                    // them.
                    //
                    // Found by pulling on a different thread: a "recorded
                    // delta" comment said `pg_advisory_unlock` differs from
                    // PG only in a missing WARNING. Measuring it showed the
                    // NAME was wrong too, and that the name was wrong for
                    // the whole statement-resolved family.
                    if alias.is_none()
                        && let Some(n) = spg_sql::ast::figure_column_name(expr)
                    {
                        let before = core::mem::replace(
                            expr,
                            spg_sql::ast::Expr::Literal(spg_sql::ast::Literal::Null),
                        );
                        let mut e = before;
                        self.resolve_sequence_calls_in_expr(&mut e)?;
                        // Only claim the name when the rewrite actually
                        // happened; otherwise the ordinary naming path is
                        // still in charge and adding an alias here would
                        // change what `*`-expansion and DISTINCT see.
                        if spg_sql::ast::figure_column_name(&e).is_none() {
                            *alias = Some(n);
                        }
                        *expr = e;
                        continue;
                    }
                    self.resolve_sequence_calls_in_expr(expr)?;
                }
                spg_sql::ast::SelectItem::Wildcard
                | spg_sql::ast::SelectItem::QualifiedWildcard(_) => {}
            }
        }
        if let Some(w) = &mut s.where_ {
            self.resolve_sequence_calls_in_expr(w)?;
        }
        Ok(())
    }

    /// v7.17.0 Phase 1.1 — walk an Expr tree and pre-resolve any
    /// `nextval(name)` / `currval(name)` / `setval(name, value[,
    /// is_called])` FunctionCall nodes by calling the catalog and
    /// replacing the node with the resulting `Expr::Literal`.
    /// Used by INSERT VALUES / UPDATE SET / DEFAULT eval so the
    /// row-eval path sees pre-computed sequence values instead of
    /// needing mutable catalog access mid-eval.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn resolve_sequence_calls_in_expr(
        &mut self,
        expr: &mut Expr,
    ) -> Result<(), EngineError> {
        match expr {
            Expr::Literal(_) | Expr::Column(_) | Expr::Placeholder(_) => Ok(()),
            Expr::FunctionCall { name, args, .. } => {
                // Descend first so nested calls — e.g.
                // setval('seq', currval('other')) — resolve
                // innermost-first.
                for a in args.iter_mut() {
                    self.resolve_sequence_calls_in_expr(a)?;
                }
                let lc = name.to_ascii_lowercase();
                // v7.39 (round 279) — advisory locks resolve here too.
                // They mutate engine state, and the value dispatch only
                // ever sees `&EvalContext`; this statement-level pass is
                // the established home for a state-changing function
                // (nextval / setval land here for the same reason).
                // v7.40.12 — `pg_sleep` lands here for the same reason,
                // and one more: the value dispatch would have to sleep
                // while the engine lock is held, stalling every writer
                // for the duration. PG's `pg_sleep` stalls nobody. So
                // this pass RECORDS the request, folds the call to its
                // return value, and the host sleeps after it has
                // dropped the guard. Measured: PG 18.6 takes 2,082 ms
                // for `pg_sleep(2)`; SPG took 23 ms, because the value
                // dispatch answered NULL and never slept. It fooled this
                // project's own concurrency probe before anyone noticed.
                if let Some(v) = self.eval_sleep_call(&lc, args)? {
                    *expr = Expr::Literal(value_to_literal(v));
                    return Ok(());
                }
                // 9.0.0 — pg_trgm's `set_limit(real)` writes the session
                // setting `pg_trgm.similarity_threshold`, which
                // `show_limit()` and the `%` operator then read. It lands
                // here for the same reason the family above does: the
                // value dispatch only ever holds `&EvalContext`.
                if let Some(v) = self.eval_set_limit_call(&lc, args)? {
                    *expr = Expr::Cast {
                        expr: alloc::boxed::Box::new(Expr::Literal(value_to_literal(v))),
                        target: spg_sql::ast::CastTarget::Named(alloc::string::String::from(
                            "real",
                        )),
                    };
                    return Ok(());
                }
                if let Some(v) = self.eval_advisory_call(&lc, args)? {
                    *expr = Expr::Literal(value_to_literal(v));
                    return Ok(());
                }
                // v7.39 (round 287) — the large-object functions land here
                // for the same reason: lo_from_bytea / lo_put / lo_unlink
                // mutate the catalog, and the value dispatch only ever
                // holds `&EvalContext`. lo_get is read-only but resolves
                // alongside them so the whole family reads one way.
                // v7.39 (round 550) — replication slots, for the same
                // reason. The whole family used to answer NULL from the
                // value dispatch, so a setup script created nothing and
                // `pg_drop_replication_slot('nosuchslot')` reported
                // success.
                if let Some(v) = self.eval_replication_slot_call(&lc, args)? {
                    *expr = Expr::Literal(value_to_literal(v));
                    return Ok(());
                }
                if let Some(v) = self.eval_large_object_call(&lc, args)? {
                    // `lo_get` yields bytea, and the AST has no bytes
                    // literal — folding it to a bare literal would hand
                    // downstream a TEXT of the hex form, so `length()`
                    // answered 12 for five bytes. Re-attach the type.
                    *expr = if matches!(v, spg_storage::Value::Bytes(_)) {
                        Expr::Cast {
                            expr: alloc::boxed::Box::new(Expr::Literal(value_to_literal(v))),
                            target: spg_sql::ast::CastTarget::Bytea,
                        }
                    } else {
                        Expr::Literal(value_to_literal(v))
                    };
                    return Ok(());
                }
                if lc == "nextval" || lc == "currval" || lc == "setval" || lc == "lastval" {
                    // All four are `bigint` in PostgreSQL; a bare literal
                    // types as `integer` (`setval(pg_get_serial_sequence(…),
                    // n)` folds here, its name not being a literal).
                    let v = self.eval_sequence_call(&lc, args)?;
                    *expr = Expr::Cast {
                        expr: alloc::boxed::Box::new(Expr::Literal(value_to_literal(v))),
                        target: spg_sql::ast::CastTarget::BigInt,
                    };
                } else if lc == "pg_get_serial_sequence" && args.len() == 2 {
                    // v7.29 (round-23a) — resolves to the implicit
                    // sequence name so the pg_dump idiom
                    // `setval(pg_get_serial_sequence('t','c'), n)`
                    // works (the setval arm receives a literal).
                    let lit = |e: &Expr| -> Option<String> {
                        match e {
                            Expr::Literal(spg_sql::ast::Literal::String(v)) => Some(v.clone()),
                            _ => None,
                        }
                    };
                    if let (Some(t), Some(c)) = (lit(&args[0]), lit(&args[1])) {
                        let seq = serial_sequence_of(self.active_catalog(), &t, &c)
                            .map_err(EngineError::Unsupported)?;
                        *expr = Expr::Literal(match seq {
                            Some(name) => spg_sql::ast::Literal::String(name),
                            None => spg_sql::ast::Literal::Null,
                        });
                    }
                }
                Ok(())
            }
            Expr::Binary { lhs, rhs, .. } => {
                self.resolve_sequence_calls_in_expr(lhs)?;
                self.resolve_sequence_calls_in_expr(rhs)
            }
            Expr::Unary { expr, .. } => self.resolve_sequence_calls_in_expr(expr),
            Expr::Cast { expr, .. } => self.resolve_sequence_calls_in_expr(expr),
            Expr::IsNull { expr, .. } => self.resolve_sequence_calls_in_expr(expr),
            Expr::Like { expr, pattern, .. } => {
                self.resolve_sequence_calls_in_expr(expr)?;
                self.resolve_sequence_calls_in_expr(pattern)
            }
            Expr::Extract { source, .. } => self.resolve_sequence_calls_in_expr(source),
            Expr::Array(items) => {
                for it in items.iter_mut() {
                    self.resolve_sequence_calls_in_expr(it)?;
                }
                Ok(())
            }
            // Window / subquery / etc — sequence calls inside these
            // are uncommon and require separate row-eval; leave
            // untouched for now and rely on the eval-time error
            // (no sequence_resolver attached).
            _ => Ok(()),
        }
    }

    /// v7.29 (mailrs round-23a) — SERIAL/BIGSERIAL columns get their
    /// PG-style implicit sequence `<table>_<column>_seq` ON FIRST
    /// ADDRESS rather than at CREATE TABLE time, so pre-7.29 data
    /// directories gain addressability without a storage migration.
    /// The sequence is born synced to the column's current MAX so
    /// `nextval` immediately after creation continues the series.
    /// 9.0.0 — `set_limit(real)`, pg_trgm's deprecated writer for
    /// `pg_trgm.similarity_threshold`. `None` when this is not that call,
    /// so the ordinary dispatch keeps every other name.
    ///
    /// The refusals — a non-numeric argument, the extension not being
    /// installed — belong to the function, so the argument is handed to
    /// it and its answer is what gets written.
    fn eval_set_limit_call(
        &mut self,
        lc: &str,
        args: &[Expr],
    ) -> Result<Option<spg_storage::Value<'static>>, EngineError> {
        // `show_limit()` folds here TOO, and in order. It is a read, so it
        // does not need to — but it has to see the same instant PostgreSQL
        // shows it: `SELECT show_limit(), set_limit(0.7), show_limit()`
        // answers `0.3|0.7|0.7` there, left to right. Left at row time it
        // read the FINAL value wherever it stood, so the first column
        // answered 0.7. The pre-pass already walks the select list in
        // order, which is why `currval, nextval, currval` matches PG.
        let is_show = lc == "show_limit" && args.is_empty();
        if !is_show && (lc != "set_limit" || args.len() != 1) {
            return Ok(None);
        }
        let empty: alloc::vec::Vec<spg_storage::ColumnSchema> = alloc::vec::Vec::new();
        let answered = {
            let ctx = self.ev_ctx(&empty, None);
            let dummy = spg_storage::Row::new(alloc::vec::Vec::new());
            let call = Expr::FunctionCall {
                syntax: spg_sql::ast::CallSyntax::Written,
                name: alloc::string::String::from(lc),
                args: args.to_vec(),
            };
            crate::eval::eval_expr(&call, &dummy, &ctx).map_err(EngineError::Eval)?
        };
        if is_show {
            return Ok(Some(answered));
        }
        if let spg_storage::Value::Real(v) = answered {
            self.set_session_param(
                alloc::string::String::from("pg_trgm.similarity_threshold"),
                spg_sql::ast::SetValue::String(crate::eval::values::value_to_text(
                    &spg_storage::Value::Real(v),
                )),
            );
        }
        Ok(Some(answered))
    }

    /// v7.39 (round 279) — evaluate an advisory-lock call against the
    /// shared registry, or `None` when this is not one.
    ///
    /// PG's key is either one bigint or two ints packed into one; both
    /// spellings address the same space, which is why they fold into a
    /// single i64 here.
    /// v7.40.12 — `pg_sleep` / `pg_sleep_for` / `pg_sleep_until`.
    ///
    /// Records how long the host should sleep and answers with the
    /// function's own return value; the HOST sleeps once it has dropped
    /// the engine guard. Sleeping here would hold the shared lock for
    /// the whole duration and stall every writer, and PG's `pg_sleep`
    /// stalls nobody. The answer does not depend on the sleep, so
    /// deferring it changes only WHEN the client is answered — which is
    /// the entire observable point of the function.
    ///
    /// Measured on PG 18.6:
    ///
    /// ```text
    ///   pg_sleep(2)                                2,082 ms
    ///   pg_sleep(-1)                                   0 ms
    ///   pg_sleep_for('300 milliseconds')             305 ms
    ///   pg_sleep_for('0.000004 days')                348 ms   day = 86400 s
    ///   pg_sleep_for('0.0000001 months')             262 ms   month = 30 d
    ///   pg_sleep_until(now() + interval '0.4 s')     406 ms
    ///   pg_sleep_until(now() - interval '10 s')        0 ms
    /// ```
    ///
    /// SPG answered every one of them in about 20 ms.
    ///
    /// The argument is EVALUATED here rather than pattern-matched as a
    /// literal, because `pg_sleep_until(now() + interval '…')` is the
    /// idiomatic spelling and carries no literal at all. That is safe in
    /// this pass: the loop above has already folded every nested
    /// state-changing call to a literal, so evaluating what is left
    /// repeats no side effect. The evaluation borrows `self` immutably
    /// and finishes before the request is recorded.
    pub(crate) fn eval_sleep_call(
        &mut self,
        lc: &str,
        args: &[Expr],
    ) -> Result<Option<spg_storage::Value<'static>>, EngineError> {
        if !matches!(lc, "pg_sleep" | "pg_sleep_for" | "pg_sleep_until") {
            return Ok(None);
        }
        let Some(arg) = args.first() else {
            return Ok(None);
        };
        let value = {
            let cols: [spg_storage::ColumnSchema; 0] = [];
            let ctx = self.ev_ctx(&cols, None);
            let row = spg_storage::Row::new(alloc::vec::Vec::new());
            match crate::eval::eval_expr(arg, &row, &ctx) {
                Ok(v) => v,
                // Not evaluable here (a column, a parameter). Leave it
                // to the value dispatch, which keeps answering at once —
                // and say so rather than sleeping for a guess.
                Err(_) => return Ok(None),
            }
        };
        let micros = match (lc, &value) {
            // Seconds, as a number.
            ("pg_sleep", v) => match Self::sleep_seconds_of(v) {
                Some(secs) => (secs * 1_000_000.0) as i64,
                None => return Ok(None),
            },
            // An interval. Measured: a day is 86,400 s and a month is
            // 30 days, both read back from PG rather than assumed.
            // A bare string literal: PG types it `unknown` and coerces
            // it to the parameter's `interval`, so `pg_sleep_for('300
            // milliseconds')` sleeps 301 ms there. Evaluating it here
            // yields Text, so cast it the same way — without this the
            // spelling PG's own documentation uses slept 0.25 ms.
            ("pg_sleep_for", spg_storage::Value::Text(t)) => {
                match crate::eval::cast_value(
                    spg_storage::Value::text(t.as_ref()),
                    spg_sql::ast::CastTarget::Interval,
                ) {
                    Ok(spg_storage::Value::Interval {
                        months,
                        days,
                        micros,
                        ..
                    }) => {
                        let d = i64::from(months) * 30 + i64::from(days);
                        d.saturating_mul(86_400_000_000).saturating_add(micros)
                    }
                    _ => return Ok(None),
                }
            }
            (
                "pg_sleep_for",
                spg_storage::Value::Interval {
                    months,
                    days,
                    micros,
                    ..
                },
            ) => {
                let d = i64::from(*months) * 30 + i64::from(*days);
                d.saturating_mul(86_400_000_000).saturating_add(*micros)
            }
            // An absolute instant: sleep the remainder, if any.
            ("pg_sleep_until", spg_storage::Value::Timestamp(at)) => {
                let Some(clock) = self.clock else {
                    return Ok(None);
                };
                at.saturating_sub(clock())
            }
            _ => return Ok(None),
        };
        if micros > 0 {
            #[allow(clippy::cast_sign_loss)]
            self.request_sleep_us(micros as u64);
        }
        // v8.0 — record the duration and leave the CALL in the tree.
        //
        // This used to fold to a literal, which meant the answer had to
        // be expressible as one — and `ast::Literal` has no `void`, so
        // it folded to NULL and `pg_sleep(x) IS NULL` came out `t` where
        // PG 18.6 says `f`. The value dispatch answers `Value::Void`;
        // this pass only has to book the sleep the host will serve.
        Ok(None)
    }

    /// The seconds a `pg_sleep` argument names, whatever numeric shape
    /// it arrived in.
    fn sleep_seconds_of(v: &spg_storage::Value<'_>) -> Option<f64> {
        #[allow(clippy::cast_precision_loss)]
        match v {
            spg_storage::Value::Int(n) => Some(f64::from(*n)),
            spg_storage::Value::BigInt(n) => Some(*n as f64),
            spg_storage::Value::Float(f) => Some(*f),
            spg_storage::Value::Real(f) => Some(f64::from(*f)),
            spg_storage::Value::Numeric {
                scaled,
                scale,
                kind: spg_storage::NumericKind::Finite,
            } => {
                let mut d = 1.0_f64;
                for _ in 0..*scale {
                    d *= 10.0;
                }
                Some((*scaled as f64) / d)
            }
            _ => None,
        }
    }

    pub(crate) fn eval_advisory_call(
        &mut self,
        lc: &str,
        args: &[Expr],
    ) -> Result<Option<spg_storage::Value<'static>>, EngineError> {
        // v7.39 (round 417) — MySQL's advisory-lock family:
        //   GET_LOCK(name, timeout) / RELEASE_LOCK(name) / IS_FREE_LOCK(name)
        //   IS_USED_LOCK(name) / RELEASE_ALL_LOCKS().
        // Route to the same shared registry PG advisory locks use, hashing
        // the string name to an i64 with FNV-1a-64. NULL name → NULL for
        // every arm, matching MariaDB. Only under a MySQL session — a PG
        // session keeps errors on these names.
        if self.sess().speaks_mysql
            && let Some(v) = self.eval_mysql_lock_call(lc, args)?
        {
            return Ok(Some(v));
        }
        let is_take = matches!(
            lc,
            "pg_advisory_lock"
                | "pg_advisory_xact_lock"
                | "pg_advisory_lock_shared"
                | "pg_advisory_xact_lock_shared"
        );
        let is_try = matches!(
            lc,
            "pg_try_advisory_lock"
                | "pg_try_advisory_xact_lock"
                | "pg_try_advisory_lock_shared"
                | "pg_try_advisory_xact_lock_shared"
        );
        let is_unlock = matches!(lc, "pg_advisory_unlock" | "pg_advisory_unlock_shared");
        if lc == "pg_advisory_unlock_all" {
            self.advisory_unlock_all();
            // v8.0 — the side effect is done; the ANSWER is `void`, and
            // folding to a literal cannot carry one (`ast::Literal` has
            // no void). Leave the node for the value dispatch, which
            // answers `Value::Void`. Same reason as `eval_sleep_call`.
            return Ok(None);
        }
        if !(is_take || is_try || is_unlock) {
            return Ok(None);
        }
        let Some(key) = Self::advisory_key_of(args) else {
            // A non-literal key (a column, a parameter) is left for the
            // value dispatch, which keeps the old permissive answer.
            return Ok(None);
        };
        if is_take {
            // The blocking form cannot wait while the engine lock is
            // held; it takes the lock when free and returns void either
            // way, which is PG's answer for every uncontended call.
            let _ = self.advisory_try_lock(key);
            // v8.0 — see `pg_advisory_unlock_all` above: the answer is
            // `void` and a folded literal cannot carry it.
            return Ok(None);
        }
        if is_try {
            return Ok(Some(spg_storage::Value::Bool(self.advisory_try_lock(key))));
        }
        Ok(Some(spg_storage::Value::Bool(self.advisory_unlock(key))))
    }

    /// One bigint, or two ints packed high/low into the same space.
    fn advisory_key_of(args: &[Expr]) -> Option<i64> {
        let int_of = |e: &Expr| -> Option<i64> {
            match e {
                Expr::Literal(spg_sql::ast::Literal::Integer(n)) => Some(*n),
                _ => None,
            }
        };
        match args {
            [a] => int_of(a),
            [a, b] => {
                let (hi, lo) = (int_of(a)?, int_of(b)?);
                Some((hi << 32) | (lo & 0xFFFF_FFFF))
            }
            _ => None,
        }
    }

    /// v7.39 (round 417) — MySQL GET_LOCK / RELEASE_LOCK / IS_FREE_LOCK /
    /// IS_USED_LOCK / RELEASE_ALL_LOCKS. Returns None when the call is not
    /// one of these (so the caller falls through to the sequence / PG
    /// advisory path); returns Some(value) when it handled it (including a
    /// NULL for a non-literal or NULL name — matches MariaDB).
    fn eval_mysql_lock_call(
        &mut self,
        lc: &str,
        args: &[Expr],
    ) -> Result<Option<spg_storage::Value<'static>>, EngineError> {
        // Pull the lock name as a string literal, or NULL when either the
        // whole argument is NULL or the name is a non-literal (a bound
        // parameter / column / expression — MariaDB itself refuses these
        // with the same NULL answer for the constant-fold path).
        let string_lit = |e: &Expr| -> Option<Option<String>> {
            match e {
                Expr::Literal(spg_sql::ast::Literal::String(s)) => Some(Some(s.clone())),
                Expr::Literal(spg_sql::ast::Literal::Null) => Some(None),
                _ => None,
            }
        };
        match lc {
            "release_all_locks" => {
                if !args.is_empty() {
                    return Ok(None);
                }
                Ok(Some(spg_storage::Value::Int(
                    self.advisory_unlock_all_count(),
                )))
            }
            "get_lock" => {
                // GET_LOCK(name, timeout) — timeout is not honoured (there is
                // no other writer to wait for; we take when free, and if
                // held by another session return 0 immediately). MariaDB's
                // own default is "wait up to timeout"; SPG's single-process
                // model makes an uncontended lock always available and a
                // contended one impossible to release from a peer, so the
                // wait is a no-op either way.
                if args.len() != 2 {
                    return Ok(None);
                }
                let Some(name) = string_lit(&args[0]) else {
                    return Ok(None);
                };
                let Some(name) = name else {
                    return Ok(Some(spg_storage::Value::Null));
                };
                let key = mysql_lock_key(&name);
                let got = self.advisory_try_lock(key);
                Ok(Some(spg_storage::Value::Int(i32::from(got))))
            }
            "release_lock" => {
                if args.len() != 1 {
                    return Ok(None);
                }
                let Some(name) = string_lit(&args[0]) else {
                    return Ok(None);
                };
                let Some(name) = name else {
                    return Ok(Some(spg_storage::Value::Null));
                };
                let key = mysql_lock_key(&name);
                let me = self.current_session_id();
                Ok(Some(match self.advisory_holder(key) {
                    None => spg_storage::Value::Null,
                    Some(owner) if owner == me => {
                        // We hold it; release one level.
                        let _ = self.advisory_unlock(key);
                        spg_storage::Value::Int(1)
                    }
                    Some(_) => spg_storage::Value::Int(0),
                }))
            }
            "is_free_lock" => {
                if args.len() != 1 {
                    return Ok(None);
                }
                let Some(name) = string_lit(&args[0]) else {
                    return Ok(None);
                };
                let Some(name) = name else {
                    return Ok(Some(spg_storage::Value::Null));
                };
                let key = mysql_lock_key(&name);
                let free = self.advisory_holder(key).is_none();
                Ok(Some(spg_storage::Value::Int(i32::from(free))))
            }
            "is_used_lock" => {
                if args.len() != 1 {
                    return Ok(None);
                }
                let Some(name) = string_lit(&args[0]) else {
                    return Ok(None);
                };
                let Some(name) = name else {
                    return Ok(Some(spg_storage::Value::Null));
                };
                let key = mysql_lock_key(&name);
                Ok(Some(match self.advisory_holder(key) {
                    None => spg_storage::Value::Null,
                    Some(owner) => spg_storage::Value::BigInt(i64::from(owner)),
                }))
            }
            _ => Ok(None),
        }
    }

    pub(crate) fn ensure_implicit_sequence(&mut self, seq_name: &str) {
        if self.active_catalog().has_sequence(seq_name) {
            return;
        }
        let Some(def) = implicit_sequences(self.active_catalog())
            .into_iter()
            .find(|d| d.name == seq_name)
        else {
            return;
        };
        let _ = self.active_catalog_mut().create_sequence(def, true);
    }

    /// v7.17.0 Phase 1.1 — evaluate a single nextval/currval/
    /// setval call. `args` are already pre-resolved Expr nodes
    /// (literals) — we extract their constant values.
    fn eval_sequence_call(
        &mut self,
        op: &str,
        args: &[Expr],
    ) -> Result<Value<'static>, EngineError> {
        // v7.37.17 — lastval(): the value most recently returned by
        // nextval() in this session. PG errors when nextval hasn't
        // been called yet; SPG matches.
        if op == "lastval" {
            // v7.39 (round 499) — the value THIS session was last given,
            // not the sequence's current value. Another session may have
            // advanced it since, and answering that hands back a number
            // this session never owned.
            let Some(seq) = self.sess().last_sequence_used.clone() else {
                return Err(EngineError::Unsupported(
                    "lastval is not yet defined in this session".into(),
                ));
            };
            let Some(&v) = self.sess().seq_currvals.get(&seq) else {
                return Err(EngineError::Unsupported(
                    "lastval is not yet defined in this session".into(),
                ));
            };
            return Ok(Value::BigInt(v));
        }
        if args.is_empty() {
            return Err(EngineError::Eval(crate::eval::EvalError::WrongArity {
                name: alloc::string::String::from(op),
                types: alloc::string::String::new(),
            }));
        }
        let seq_name = match &args[0] {
            // v7.17 dump-compat — pg_dump emits sequence names
            // schema-qualified (`'public.posts_id_seq'`).
            // 9.0.1 (C9) — through the shared spelling→key rule, so a
            // sequence in a schema is REACHED rather than folded away:
            // stripping only a leading `public.` left `nextval('sa.s')`
            // answering `relation "sa.s" does not exist`.
            Expr::Literal(spg_sql::ast::Literal::String(s)) => spg_sql::namespace::key_from_text(s),
            // v7.17 dump-compat — pg_dump also emits
            // `nextval('public.posts_id_seq'::regclass)`
            // where the cast wraps the literal. Peel the cast
            // and continue.
            Expr::Cast { expr, .. } => {
                if let Expr::Literal(spg_sql::ast::Literal::String(s)) = expr.as_ref() {
                    spg_sql::namespace::key_from_text(s)
                } else {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "{op}() first argument must be a literal sequence name"
                    )));
                }
            }
            other => {
                return Err(EngineError::Unsupported(alloc::format!(
                    "{op}() first argument must be a literal sequence name, got {other:?}"
                )));
            }
        };
        // v7.39 — a read-only transaction refuses the sequence functions
        // that MOVE the counter, and PG names the FUNCTION rather than the
        // statement. Measured on PG 18.6 inside `BEGIN READ ONLY`:
        //
        //   SELECT nextval('sq')  ->  cannot execute nextval() in a read-only transaction
        //   SELECT setval('sq',5) ->  cannot execute setval() in a read-only transaction
        //
        // The statement-level check cannot see these: they arrive inside a
        // plain SELECT, which writes nothing by itself. `currval` and
        // `lastval` only read the session's last value and are allowed.
        if matches!(op, "nextval" | "setval")
            && self.sess().current_tx_read_only
            && self
                .current_tx
                .is_some_and(|id| self.tx_catalogs.contains_key(&id))
        {
            return Err(EngineError::Unsupported(alloc::format!(
                "cannot execute {op}() in a read-only transaction"
            )));
        }
        self.ensure_implicit_sequence(&seq_name);
        // v7.39 (read01 round 60) — sequence privileges. PG: nextval needs USAGE
        // or UPDATE, currval needs USAGE or SELECT, setval needs UPDATE alone.
        // The message names the SEQUENCE, not a table.
        {
            use spg_storage::priv_bits as pb;
            let wanted = match op {
                "nextval" => pb::USAGE | pb::UPDATE,
                "currval" | "lastval" => pb::USAGE | pb::SELECT,
                "setval" => pb::UPDATE,
                _ => 0,
            };
            if wanted != 0 {
                self.acl_require_sequence(&seq_name, wanted)?;
            }
        }
        match op {
            "nextval" => {
                // v7.39 (round 497) — a sequence's VALUE is not
                // transactional. PG advances shared state that a rollback
                // does not give back, precisely so two sessions can never
                // receive the same number; `nextval` is documented as never
                // rolled back.
                //
                // Going through the transaction's shadow catalog broke both
                // halves, measured over pgwire against PG18 (`iso_matrix2`):
                // `BEGIN; nextval; ROLLBACK; nextval` handed out 2 twice,
                // and a session inside a transaction and one outside it BOTH
                // received 1. Any SERIAL / `DEFAULT nextval(…)` column could
                // duplicate under concurrency.
                //
                // The committed catalog is the shared state, so that is
                // where the counter moves. A sequence the transaction itself
                // CREATED is not there yet and keeps using the shadow — its
                // definition is still transactional, which is also PG.
                let v = if crate::stmt_sequences::holds(&seq_name) {
                    crate::stmt_sequences::draw(&seq_name)
                } else if self.world.catalog.has_sequence(&seq_name) {
                    self.world.catalog.sequence_next_value(&seq_name)
                } else {
                    self.active_catalog_mut().sequence_next_value(&seq_name)
                }
                .map_err(EngineError::Storage)?;
                // Register for lastval() and currval() — both are
                // session-local (round 499).
                self.sess_mut().last_sequence_used = Some(seq_name.clone());
                self.sess_mut().seq_currvals.insert(seq_name.clone(), v);
                Ok(Value::BigInt(v))
            }
            "currval" => {
                // v7.39 (round 499) — session-local, per PG: the number
                // THIS session was given, and an error when it has not
                // called `nextval` on this sequence.
                //
                // It deliberately does NOT read the sequence's current
                // value: another session may have advanced it, and
                // answering that hands back a number this session never
                // owned — which a caller then uses as a foreign key.
                // Measured before this (`iso_session` T1): a connection
                // that had never called `nextval` got an answer.
                //
                // The sequence must still exist, so the lookup runs first
                // and its error wins — PG reports the missing relation
                // rather than the session rule.
                if self.world.catalog.has_sequence(&seq_name) {
                    let _ = self
                        .world
                        .catalog
                        .sequence_current_value(&seq_name)
                        .map_err(EngineError::Storage)?;
                } else {
                    let _ = self
                        .active_catalog()
                        .sequence_current_value(&seq_name)
                        .map_err(EngineError::Storage)?;
                }
                let Some(&v) = self.sess().seq_currvals.get(&seq_name) else {
                    // 9.0.1 (C9) — the BARE name, which is what PG 18.6
                    // prints for a sequence in a schema (measured:
                    // `currval('sq1.s')` says `sequence "s"`). Printing
                    // the stored key put its NUL separator on the wire.
                    return Err(EngineError::Unsupported(alloc::format!(
                        "currval of sequence {:?} is not yet defined in this session",
                        spg_sql::namespace::bare_of(&seq_name)
                    )));
                };
                Ok(Value::BigInt(v))
            }
            "setval" => {
                if args.len() < 2 || args.len() > 3 {
                    return Err(EngineError::Unsupported(
                        // v7.39.2 — the ONE arity site that keeps its own
                        // sentence: this check runs before evaluation, on
                        // unevaluated `Expr`s, so it cannot name the
                        // argument types PostgreSQL's message carries.
                        alloc::format!("setval() takes 2 or 3 arguments, got {}", args.len()),
                    ));
                }
                let value = match &args[1] {
                    Expr::Literal(spg_sql::ast::Literal::Integer(n)) => *n,
                    other => {
                        return Err(EngineError::Unsupported(alloc::format!(
                            "setval() value argument must be a literal integer, got {other:?}"
                        )));
                    }
                };
                let is_called = if args.len() == 3 {
                    match &args[2] {
                        Expr::Literal(spg_sql::ast::Literal::Bool(b)) => *b,
                        other => {
                            return Err(EngineError::Unsupported(alloc::format!(
                                "setval() is_called argument must be a literal BOOL, got {other:?}"
                            )));
                        }
                    }
                } else {
                    true
                };
                // Same shared state as `nextval` — PG does not roll setval
                // back either.
                let v = if crate::stmt_sequences::holds(&seq_name) {
                    crate::stmt_sequences::set(&seq_name, value, is_called)
                } else if self.world.catalog.has_sequence(&seq_name) {
                    self.world
                        .catalog
                        .sequence_set_value(&seq_name, value, is_called)
                } else {
                    self.active_catalog_mut()
                        .sequence_set_value(&seq_name, value, is_called)
                }
                .map_err(EngineError::Storage)?;
                Ok(Value::BigInt(v))
            }
            other => Err(EngineError::Unsupported(alloc::format!(
                "unknown sequence op {other:?}"
            ))),
        }
    }
}

impl Engine {
    /// v7.39 (round 287) — PG's server-side large-object functions.
    ///
    /// Returns `Ok(None)` when `lc` is not one of them, or when an
    /// argument is not a literal (a column reference is left for the
    /// ordinary value dispatch, which reports the function as unknown —
    /// the same shape the sequence family uses).
    ///
    /// Offsets are 0-based, which is PG's convention here and NOT the
    /// 1-based one `substring` uses: `lo_get(o,1,3)` over 'Hello' is
    /// 'ell'. Measured, not assumed.
    /// v7.39 (round 550) — `pg_create_*_replication_slot` /
    /// `pg_drop_replication_slot`.
    ///
    /// PG's own shapes, measured: creating one answers the slot's name
    /// (a record whose first field is the name), dropping a slot that
    /// is not there raises `replication slot "x" does not exist`, and
    /// creating one that already exists raises the matching message.
    ///
    /// SPG keeps the RECORD — which is what a setup script and every
    /// monitoring query read — and `pg_replication_slots.wal_status`
    /// says `unreserved`, PG's own word for a slot that no longer holds
    /// WAL back. That is the truthful half; retention is recorded work.
    pub(crate) fn eval_replication_slot_call(
        &mut self,
        lc: &str,
        args: &[Expr],
    ) -> Result<Option<spg_storage::Value<'static>>, EngineError> {
        use spg_storage::Value;
        if !matches!(
            lc,
            "pg_create_physical_replication_slot"
                | "pg_create_logical_replication_slot"
                | "pg_drop_replication_slot"
        ) {
            return Ok(None);
        }
        let text_arg = |i: usize| -> Option<alloc::string::String> {
            match crate::conversions::literal_expr_to_value_in(
                args.get(i)?.clone(),
                Some(self.active_catalog()),
            ) {
                Ok(Value::Text(t)) => Some(t.to_string()),
                _ => None,
            }
        };
        let Some(name) = text_arg(0) else {
            return Ok(None);
        };
        match lc {
            "pg_drop_replication_slot" => {
                self.active_catalog_mut()
                    .drop_replication_slot(&name)
                    .map_err(EngineError::Unsupported)?;
                Ok(Some(Value::Null))
            }
            _ => {
                let logical = lc == "pg_create_logical_replication_slot";
                let plugin = if logical {
                    text_arg(1).unwrap_or_default()
                } else {
                    alloc::string::String::new()
                };
                self.active_catalog_mut()
                    .create_replication_slot(
                        &name,
                        &plugin,
                        if logical { "logical" } else { "physical" },
                    )
                    .map_err(EngineError::Unsupported)?;
                // PG answers the record `(slot_name, lsn)`; the name is
                // the field every caller reads.
                Ok(Some(Value::text(name)))
            }
        }
    }

    pub(crate) fn eval_large_object_call(
        &mut self,
        lc: &str,
        args: &[Expr],
    ) -> Result<Option<spg_storage::Value<'static>>, EngineError> {
        use spg_storage::Value;
        if !matches!(
            lc,
            "lo_from_bytea"
                | "lo_get"
                | "lo_put"
                | "lo_unlink"
                | "lo_create"
                | "lo_creat"
                | "lo_open"
                | "loread"
                | "lowrite"
                | "lo_lseek"
                | "lo_lseek64"
                | "lo_tell"
                | "lo_tell64"
                | "lo_close"
                | "lo_truncate"
                | "lo_truncate64"
        ) {
            return Ok(None);
        }
        // Fold each argument through the catalog-aware literal
        // evaluator rather than pattern-matching token shapes: a bytea
        // argument arrives as `Cast { String, Bytea }`, not as a literal,
        // and the same is true of every other coerced spelling.
        let mut vals: alloc::vec::Vec<spg_storage::Value<'static>> =
            alloc::vec::Vec::with_capacity(args.len());
        for a in args {
            match crate::conversions::literal_expr_to_value_in(
                a.clone(),
                Some(self.active_catalog()),
            ) {
                Ok(v) => vals.push(v),
                // Not foldable (a column, a subquery) — leave the call
                // alone, exactly as the sequence family does.
                Err(_) => return Ok(None),
            }
        }
        let int_arg = |i: usize| -> Option<i64> {
            match vals.get(i)? {
                Value::SmallInt(n) => Some(i64::from(*n)),
                Value::Int(n) => Some(i64::from(*n)),
                Value::BigInt(n) => Some(*n),
                _ => None,
            }
        };
        let bytes_arg = |i: usize| -> Option<alloc::vec::Vec<u8>> {
            match vals.get(i)? {
                Value::Bytes(b) => Some(b.to_vec()),
                Value::Text(t) => crate::conversions::decode_bytea_literal(t).ok(),
                _ => None,
            }
        };
        let missing = |oid: i64| {
            EngineError::Unsupported(alloc::format!("large object {oid} does not exist"))
        };
        match lc {
            "lo_creat" | "lo_create" => {
                let Some(req) = int_arg(0) else {
                    return Ok(None);
                };
                // lo_creat(-1) and lo_create(0) both mean "pick an OID".
                let want = u32::try_from(req).unwrap_or(0);
                let oid = self
                    .active_catalog_mut()
                    .create_large_object(want, alloc::vec::Vec::new())
                    .map_err(EngineError::Unsupported)?;
                Ok(Some(Value::Int(i32::try_from(oid).unwrap_or(0))))
            }
            "lo_from_bytea" => {
                let (Some(req), Some(data)) = (int_arg(0), bytes_arg(1)) else {
                    return Ok(None);
                };
                let want = u32::try_from(req).unwrap_or(0);
                let oid = self
                    .active_catalog_mut()
                    .create_large_object(want, data)
                    .map_err(EngineError::Unsupported)?;
                Ok(Some(Value::Int(i32::try_from(oid).unwrap_or(0))))
            }
            "lo_get" => {
                let Some(oid) = int_arg(0) else {
                    return Ok(None);
                };
                let key = u32::try_from(oid).map_err(|_| missing(oid))?;
                let all = self
                    .active_catalog()
                    .large_object(key)
                    .ok_or_else(|| missing(oid))?
                    .to_vec();
                if args.len() == 1 {
                    return Ok(Some(Value::Bytes(all.into())));
                }
                let (Some(off), Some(len)) = (int_arg(1), int_arg(2)) else {
                    return Ok(None);
                };
                let start = usize::try_from(off).unwrap_or(0).min(all.len());
                let end = start
                    .saturating_add(usize::try_from(len).unwrap_or(0))
                    .min(all.len());
                Ok(Some(Value::Bytes(all[start..end].to_vec().into())))
            }
            "lo_put" => {
                let (Some(oid), Some(off), Some(data)) = (int_arg(0), int_arg(1), bytes_arg(2))
                else {
                    return Ok(None);
                };
                let key = u32::try_from(oid).map_err(|_| missing(oid))?;
                self.active_catalog_mut()
                    .put_large_object(key, usize::try_from(off).unwrap_or(0), &data)
                    .map_err(EngineError::Unsupported)?;
                // PG's lo_put returns void.
                Ok(Some(Value::Null))
            }
            "lo_unlink" => {
                let Some(oid) = int_arg(0) else {
                    return Ok(None);
                };
                let key = u32::try_from(oid).map_err(|_| missing(oid))?;
                if self.active_catalog_mut().unlink_large_object(key) {
                    Ok(Some(Value::Int(1)))
                } else {
                    Err(missing(oid))
                }
            }
            // ---- the descriptor family (round 306, V28) -------------
            //
            // These share one session-scoped table, emptied when the
            // transaction ends. Modes are PG's: INV_WRITE 0x20000,
            // INV_READ 0x40000. Only the write bit is remembered —
            // reading needs no permission in PG (measured: a
            // write-only descriptor reads fine).
            "lo_open" => {
                let (Some(oid), Some(mode)) = (int_arg(0), int_arg(1)) else {
                    return Ok(None);
                };
                if mode & 0x0006_0000 == 0 {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "invalid flags for opening a large object: {mode}"
                    )));
                }
                let key = u32::try_from(oid).map_err(|_| missing(oid))?;
                if self.active_catalog().large_object(key).is_none() {
                    return Err(missing(oid));
                }
                let fd = self.sess().lo_next_fd;
                self.sess_mut().lo_next_fd = self.sess().lo_next_fd.saturating_add(1);
                self.sess_mut().lo_descriptors.insert(
                    fd,
                    crate::LargeObjectDescriptor {
                        oid: key,
                        pos: 0,
                        writable: mode & 0x0002_0000 != 0,
                    },
                );
                Ok(Some(Value::Int(fd)))
            }
            "loread" => {
                let (Some(fd), Some(len)) = (int_arg(0), int_arg(1)) else {
                    return Ok(None);
                };
                let d = *self.lo_descriptor(fd)?;
                let all = self
                    .active_catalog()
                    .large_object(d.oid)
                    .ok_or_else(|| missing(i64::from(d.oid)))?;
                let start = usize::try_from(d.pos).unwrap_or(usize::MAX).min(all.len());
                // A negative length reads nothing — PG answers an empty
                // bytea rather than erroring.
                let want = usize::try_from(len).unwrap_or(0);
                let end = start.saturating_add(want).min(all.len());
                let out = all[start..end].to_vec();
                self.lo_descriptor_mut(fd)?.pos = end as u64;
                Ok(Some(Value::Bytes(out.into())))
            }
            "lowrite" => {
                let (Some(fd), Some(data)) = (int_arg(0), bytes_arg(1)) else {
                    return Ok(None);
                };
                let d = *self.lo_descriptor(fd)?;
                if !d.writable {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "large object descriptor {fd} was not opened for writing"
                    )));
                }
                let at = usize::try_from(d.pos).unwrap_or(usize::MAX);
                // `put_large_object` zero-fills a gap, which is what PG
                // does when the position is past the end.
                self.active_catalog_mut()
                    .put_large_object(d.oid, at, &data)
                    .map_err(EngineError::Unsupported)?;
                let written = data.len();
                self.lo_descriptor_mut(fd)?.pos = d.pos.saturating_add(written as u64);
                Ok(Some(Value::Int(i32::try_from(written).unwrap_or(0))))
            }
            "lo_lseek" | "lo_lseek64" => {
                let (Some(fd), Some(off), Some(whence)) = (int_arg(0), int_arg(1), int_arg(2))
                else {
                    return Ok(None);
                };
                let d = *self.lo_descriptor(fd)?;
                let size = self
                    .active_catalog()
                    .large_object(d.oid)
                    .map_or(0i64, |b| b.len() as i64);
                let base = match whence {
                    0 => 0,
                    1 => i64::try_from(d.pos).unwrap_or(i64::MAX),
                    2 => size,
                    _ => {
                        return Err(EngineError::Unsupported(alloc::format!(
                            "invalid whence setting: {whence}"
                        )));
                    }
                };
                let target = base.saturating_add(off);
                if target < 0 {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "invalid large object seek target: {target}"
                    )));
                }
                self.lo_descriptor_mut(fd)?.pos = target as u64;
                Ok(Some(if lc == "lo_lseek" {
                    Value::Int(i32::try_from(target).unwrap_or(i32::MAX))
                } else {
                    Value::BigInt(target)
                }))
            }
            "lo_tell" | "lo_tell64" => {
                let Some(fd) = int_arg(0) else {
                    return Ok(None);
                };
                let pos = i64::try_from(self.lo_descriptor(fd)?.pos).unwrap_or(i64::MAX);
                Ok(Some(if lc == "lo_tell" {
                    Value::Int(i32::try_from(pos).unwrap_or(i32::MAX))
                } else {
                    Value::BigInt(pos)
                }))
            }
            "lo_close" => {
                let Some(fd) = int_arg(0) else {
                    return Ok(None);
                };
                // Validate before removing so a stale descriptor gets
                // the same wording every other call does.
                self.lo_descriptor(fd)?;
                let key = i32::try_from(fd).unwrap_or(-1);
                self.sess_mut().lo_descriptors.remove(&key);
                Ok(Some(Value::Int(0)))
            }
            "lo_truncate" | "lo_truncate64" => {
                let (Some(fd), Some(len)) = (int_arg(0), int_arg(1)) else {
                    return Ok(None);
                };
                let d = *self.lo_descriptor(fd)?;
                if !d.writable {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "large object descriptor {fd} was not opened for writing"
                    )));
                }
                self.active_catalog_mut()
                    .truncate_large_object(d.oid, usize::try_from(len).unwrap_or(0))
                    .map_err(EngineError::Unsupported)?;
                Ok(Some(Value::Int(0)))
            }
            _ => Ok(None),
        }
    }

    /// Look up an open descriptor, with PG's wording for a stale or
    /// never-opened one. The same message covers "closed", "from a
    /// finished transaction", and "never existed" — as it does in PG.
    fn lo_descriptor(&self, fd: i64) -> Result<&crate::LargeObjectDescriptor, EngineError> {
        let key = i32::try_from(fd).unwrap_or(-1);
        self.sess().lo_descriptors.get(&key).ok_or_else(|| {
            EngineError::Unsupported(alloc::format!("invalid large-object descriptor: {fd}"))
        })
    }

    fn lo_descriptor_mut(
        &mut self,
        fd: i64,
    ) -> Result<&mut crate::LargeObjectDescriptor, EngineError> {
        let key = i32::try_from(fd).unwrap_or(-1);
        self.sess_mut().lo_descriptors.get_mut(&key).ok_or_else(|| {
            EngineError::Unsupported(alloc::format!("invalid large-object descriptor: {fd}"))
        })
    }
}

/// 8.0.3 — the backing sequence of every auto-increment column that no
/// statement has addressed yet, as `ensure_implicit_sequence` would create
/// it: named `<table>_<column>_seq`, owned by the column, standing at the
/// table's own counter.
///
/// Such a sequence exists in PostgreSQL from the CREATE TABLE on. Here it
/// was created only when something named it, so until then no catalog
/// listed it, and `pg_dump` wrote a column default naming a sequence the
/// dump never created — the restore stopped on it.
pub(crate) fn implicit_sequences(
    cat: &spg_storage::Catalog,
) -> alloc::vec::Vec<spg_storage::SequenceDef> {
    let mut out = alloc::vec::Vec::new();
    for tname in cat.table_names() {
        let Some(table) = cat.get(&tname) else {
            continue;
        };
        for (i, col) in table.schema().columns.iter().enumerate() {
            // A default that names its own sequence has no implicit one.
            if !col.auto_increment || col.default_text.is_some() {
                continue;
            }
            let name = alloc::format!("{tname}_{}_seq", col.name);
            if cat.has_sequence(&name) {
                continue;
            }
            let last = table.next_auto_value(i).unwrap_or(1) - 1;
            // 9.0.2 — the sequence takes the COLUMN's type, as
            // PostgreSQL 18.6 creates it (measured): `smallserial` is
            // `smallint` to 32767, `serial` is `integer` to 2147483647,
            // `bigserial` is `bigint`. Every one was `bigint`, so a dump
            // lost `AS integer` and a restore made a `bigint` sequence.
            let (data_type, max_value) = match col.ty {
                spg_storage::DataType::SmallInt => {
                    (spg_storage::SequenceDataType::SmallInt, i64::from(i16::MAX))
                }
                spg_storage::DataType::Int => {
                    (spg_storage::SequenceDataType::Int, i64::from(i32::MAX))
                }
                _ => (spg_storage::SequenceDataType::BigInt, i64::MAX),
            };
            out.push(spg_storage::SequenceDef {
                name,
                data_type,
                start: 1,
                increment: 1,
                min_value: 1,
                max_value,
                cache: 1,
                cycle: false,
                owned_by: Some((tname.clone(), col.name.clone())),
                // 9.0.0 — a sequence nobody has called yet answers its
                // START, and PostgreSQL's is 1. This said `0` for an
                // empty table, which was invisible while the insert path
                // derived ids from the table's max and became `id = 0`
                // the moment the sequence became the counter.
                last_value: if last > 0 { last } else { 1 },
                is_called: last > 0,
                owner: None,
                acl: alloc::vec::Vec::new(),
            });
        }
    }
    out
}

/// 9.0.3 — `pg_get_serial_sequence(table, column)`: the sequence the
/// column OWNS — a serial column's own, an identity's, or one given
/// `OWNED BY` it — written with its schema, as PostgreSQL 18.6 writes it
/// (`public.t_id_seq`, `sa.x_id_seq`). `None` for a column that owns no
/// sequence.
///
/// There were two implementations, and both dropped the table's schema
/// (`pg_get_serial_sequence('sa.x', 'id')` answered `relation "x" does
/// not exist`) and made the answer up as `public.<table>_<column>_seq`,
/// whatever the sequence is really called and wherever it lives.
///
/// # Errors
/// PostgreSQL's words for a relation or column that does not exist.
pub(crate) fn serial_sequence_of(
    cat: &spg_storage::Catalog,
    table: &str,
    column: &str,
) -> Result<Option<String>, String> {
    let qualified = table.trim().rsplit_once('.').is_some();
    let key = spg_sql::namespace::key_from_text(table);
    let Some(t) = cat.get_written(&key, qualified) else {
        return Err(alloc::format!(
            "relation \"{}\" does not exist",
            table.trim()
        ));
    };
    let table_key = t.schema().name.clone();
    if !t.schema().columns.iter().any(|c| c.name == column) {
        return Err(alloc::format!(
            "column \"{column}\" of relation \"{}\" does not exist",
            spg_sql::namespace::bare_of(&table_key)
        ));
    }
    Ok(catalog_sequences(cat)
        .into_iter()
        .find(|(_, def)| {
            def.owned_by
                .as_ref()
                .is_some_and(|(t, c)| *t == table_key && c == column)
        })
        .map(|(seq_key, _)| spg_sql::namespace::written_sql(&seq_key, true)))
}

/// 8.0.3 — every sequence a catalog lists, in the order oids are assigned:
/// the created ones, then the implicit ones.
pub(crate) fn catalog_sequences(
    cat: &spg_storage::Catalog,
) -> alloc::vec::Vec<(String, alloc::borrow::Cow<'_, spg_storage::SequenceDef>)> {
    let mut out: alloc::vec::Vec<(String, alloc::borrow::Cow<'_, spg_storage::SequenceDef>)> = cat
        .sequences_all()
        .iter()
        .map(|(k, v)| (k.clone(), alloc::borrow::Cow::Borrowed(v)))
        .collect();
    out.extend(
        implicit_sequences(cat)
            .into_iter()
            .map(|d| (d.name.clone(), alloc::borrow::Cow::Owned(d))),
    );
    out
}
