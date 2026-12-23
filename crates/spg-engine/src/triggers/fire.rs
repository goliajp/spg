//! Firing one row-level trigger: its TG_* variables, DECLARE block and
//! body, with NEW and OLD in scope.

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

use super::*;

/// Fire one row-level trigger; an AFTER trigger's (`is_after`) outcome
/// carries the NEW row unchanged, and callers ignore it.
#[allow(clippy::too_many_arguments)] // each is independent of the others
pub fn fire_row_trigger(
    function: &FunctionDef,
    new_row: Option<Row<'static>>,
    old_row: Option<&Row<'static>>,
    table_name: &str,
    columns: &[ColumnSchema],
    params: &[Value<'static>],
    default_text_search_config: Option<&str>,
    is_after: bool,
    // the firing trigger, for the TG_* variables (`TG_OP`, `TG_NAME` …)
    tg: &TgMeta<'_>,
    // v7.39 (round 757, F31-B3) — see [`NoticeSink`].
    notice_sink: Option<&NoticeSink>,
) -> Result<(TriggerOutcome, Vec<DeferredEmbeddedStmt>), TriggerError> {
    let (row, cfg) = ((new_row, old_row), default_text_search_config);
    fire_row_trigger_reading(
        function,
        row,
        table_name,
        columns,
        params,
        cfg,
        is_after,
        tg,
        notice_sink,
        (None, &[]),
    )
}

/// [`fire_row_trigger`], with the body's queries run by `reader` and its
/// bare type names read as `types`, the shadowed names of the session's path.
#[allow(clippy::too_many_arguments)]
pub(crate) fn fire_row_trigger_reading(
    function: &FunctionDef,
    (new_row, old_row): (Option<Row<'static>>, Option<&Row<'static>>),
    table_name: &str,
    columns: &[ColumnSchema],
    params: &[Value<'static>],
    default_text_search_config: Option<&str>,
    is_after: bool,
    tg: &TgMeta<'_>,
    notice_sink: Option<&NoticeSink>,
    (reader, types): (
        Option<&crate::trigger_reads::TriggerReader>,
        &[(String, String)],
    ),
) -> Result<(TriggerOutcome, Vec<DeferredEmbeddedStmt>), TriggerError> {
    let rows = (new_row, old_row);
    let at = (table_name, columns, params, default_text_search_config);
    fire_with(
        function,
        rows,
        at,
        (is_after, tg),
        notice_sink,
        (reader, None, types),
    )
}

/// A row trigger whose SQL goes through the current engine, so its next query
/// can see what it wrote.
pub(crate) fn fire_row_trigger_live(
    function: &FunctionDef,
    rows: (Option<Row<'static>>, Option<&Row<'static>>),
    (table_name, columns, default_text_search_config): (&str, &[ColumnSchema], Option<&str>),
    (is_after, tg): (bool, &TgMeta<'_>),
    live: &crate::plpgsql::LiveHooks<'_>,
) -> Result<TriggerOutcome, TriggerError> {
    let at = (table_name, columns, &[][..], default_text_search_config);
    fire_with(
        function,
        rows,
        at,
        (is_after, tg),
        Some(live.notices),
        (None, Some(live), live.types),
    )
    .map(|(outcome, _)| outcome)
}

#[allow(clippy::type_complexity)]
fn fire_with(
    function: &FunctionDef,
    (new_row, old_row): (Option<Row<'static>>, Option<&Row<'static>>),
    (table_name, columns, params, default_text_search_config): (
        &str,
        &[ColumnSchema],
        &[Value<'static>],
        Option<&str>,
    ),
    (is_after, tg): (bool, &TgMeta<'_>),
    notice_sink: Option<&NoticeSink>,
    (reader, live, types): (
        Option<&crate::trigger_reads::TriggerReader>,
        Option<&crate::plpgsql::LiveHooks<'_>>,
        &[(String, String)],
    ),
) -> Result<(TriggerOutcome, Vec<DeferredEmbeddedStmt>), TriggerError> {
    let name = function.name.as_str();
    let into = reader.map(|r| move |s: &spg_sql::ast::Statement| r.select_into(name, s));
    let query = reader.map(|r| move |s: &spg_sql::ast::Statement| r.for_query(name, s));
    let check =
        reader.map(|r| move |s: &spg_sql::ast::Statement| r.refuse_duplicate_names(name, s));
    let check: Option<&WriteResolver<'_>> = check.as_ref().map(|f| f as _);
    let into: Option<&SelectIntoResolver<'_>> = match live {
        Some(h) => Some(h.select_into),
        None => into.as_ref().map(|f| f as _),
    };
    let query: Option<&ForQueryResolver<'_>> = match live {
        Some(h) => Some(h.for_query),
        None => query.as_ref().map(|f| f as _),
    };
    if !function.language.eq_ignore_ascii_case("plpgsql") {
        return Err(TriggerError::UnsupportedConstruct {
            function: function.name.clone(),
            detail: format!(
                "v7.12.4 only invokes LANGUAGE plpgsql trigger functions; \
                 {:?} declares LANGUAGE {}",
                function.name, function.language
            ),
        });
    }
    let _stored = crate::replay_mode::running_stored(function.older_release);
    crate::fn_body::nul_refused(function, |sqlstate, message| TriggerError::Sql {
        function: function.name.clone(),
        sqlstate,
        message,
    })?;
    let path = crate::fn_body::reading::Path::Types(types);
    let mut block = crate::fn_body::reading::parse_plpgsql(&function.body, function, path)
        .map_err(|e| TriggerError::UnparseableBody {
            function: function.name.clone(),
            detail: format!("{e}"),
        })?;
    let user_calls = match (live, reader) {
        (Some(h), _) => (h.user_calls)(&block),
        (None, Some(r)) => {
            crate::plpgsql::user_calls::declared(r.engine().active_catalog(), &block)
        }
        (None, None) => None,
    };
    block.declarations.splice(0..0, user_calls);
    // v7.12.6 — initialise local variable scope from the DECLARE
    // block. Each init expr (if any) evaluates against the
    // so-far-bound scope + the NEW/OLD context, so later DECLAREs can reference earlier ones.
    let mut locals: BTreeMap<String, Value<'static>> = BTreeMap::new();
    diagnostics::set_found(&mut locals, false);
    // v7.39 (read01 round 82) — the TG_* magic variables, bound before the
    // DECLARE block so an initialiser may reference them. PG names them
    // case-insensitively; the interpreter lowercases identifiers, so lowercase
    // keys are what a `TG_OP` reference resolves to.
    locals.insert(
        "tg_op".into(),
        Value::text::<alloc::string::String>(tg.op.into()),
    );
    locals.insert(
        "tg_when".into(),
        Value::text::<alloc::string::String>(if is_after { "AFTER" } else { "BEFORE" }.into()),
    );
    locals.insert(
        "tg_level".into(),
        Value::text::<alloc::string::String>(tg.level.into()),
    );
    locals.insert(
        "tg_name".into(),
        Value::text::<alloc::string::String>(tg.name.into()),
    );
    let bare = spg_sql::namespace::bare_of(table_name);
    let schema = spg_sql::namespace::schema_of(table_name);
    for (name, value) in [
        ("tg_table_name", bare),
        ("tg_relname", bare),
        ("tg_table_schema", schema),
    ] {
        locals.insert(
            name.into(),
            Value::text::<alloc::string::String>(value.into()),
        );
    }
    locals.insert("tg_nargs".into(), Value::Int(0));
    let depth = tg.depth;
    locals.insert(
        crate::plpgsql::TRIGGER_DEPTH.into(),
        Value::Int(depth as i32),
    );
    // a routine the body calls through the engine runs this deep too
    let _depth = reader.map(|r| DepthGuard::enter(&r.engine().sess().trigger_depth, depth));
    let label = crate::plpgsql::routine_label(function);
    use crate::plpgsql::conflicts::{Conflicts, IsVariable};
    let find = reader.map(|r| move |s: &_, v: &IsVariable<'_>| r.conflicts(s, v));
    let find: Option<&Conflicts<'_>> = find.as_ref().map(|f| f as _);
    let refuse =
        reader.map(|r| move |s: &_, calls: usize| r.engine().refuse_executed_position(s, calls));
    let own = Trace {
        conflicts: find,
        names: Some(types),
        two_positions: refuse.as_ref().map(|f| f as _),
        ..Trace::new(&label)
    };
    let trace = live.map_or(&own, |h| h.trace);
    // the error names where in the function it happened
    let framed = |e: TriggerError| {
        let cause = crate::plpgsql::errors::into_eval_error(e);
        // a live body's runner frames its own errors
        let cause = match live {
            Some(_) => cause,
            None => crate::plpgsql::errors::with_frame(cause, trace),
        };
        TriggerError::EvalFailed {
            function: function.name.clone(),
            cause,
        }
    };
    declare_init::init_locals_from_declarations(
        &block.declarations,
        &mut locals,
        new_row.as_ref(),
        old_row,
        columns,
        table_name,
        params,
        default_text_search_config,
        &function.name,
        into,
        Some(trace),
    )
    .map_err(framed)?;
    let mut current_new = new_row;
    trace.reads(super::moved_path::Source::Whole(&function.body), &block);
    let ctx = BodyCtx {
        function: &function.name,
        table_name,
        columns,
        params,
        default_text_search_config,
        is_after,
        select_into_resolver: into,
        notice_sink,
        for_query_resolver: query,
        put_off_check: check,
        // A trigger function is not set-returning.
        set_sink: None,
        write_resolver: live.map(|h| h.write),
        savepoint: live.map(|h| h.savepoint),
        trace: Some(trace),
        root: &block,
        rows: core::cell::Cell::new(0),
    };
    let mut deferred: Vec<DeferredEmbeddedStmt> = Vec::new();
    let outcome = match execute_stmts(
        &block.statements,
        &mut current_new,
        old_row,
        &mut locals,
        &ctx,
        &mut deferred,
    )
    .map_err(framed)?
    {
        BodyOutcome::Return(ReturnTarget::Expr(e)) => {
            let rows = (current_new.as_ref(), old_row);
            (returned_row(&e, rows, &locals, &ctx))
                .map_err(|cause| TriggerError::EvalFailed {
                    function: function.name.clone(),
                    cause,
                })
                .map_err(framed)?
        }
        BodyOutcome::Return(target) => resolve_return(target, current_new, old_row),
        // Body fell off without an explicit RETURN. PL/pgSQL
        // default is `RETURN NULL`; we mirror — the BEFORE trigger then skips the row.
        BodyOutcome::FellThrough | BodyOutcome::Break(_) | BodyOutcome::Continue(_) => {
            TriggerOutcome::Skip
        }
    };
    Ok((outcome, deferred))
}

/// `RETURN <expression>`: the row it evaluates to, written in the table's
/// columns by field name (positionally for an anonymous `ROW(…)`); NULL
/// skips the row.
fn returned_row(
    e: &Expr,
    (new, old): (Option<&Row<'static>>, Option<&Row<'static>>),
    locals: &BTreeMap<String, Value>,
    ctx: &BodyCtx<'_>,
) -> Result<TriggerOutcome, EvalError> {
    let v = eval_with_new_old_and_locals(
        e,
        new,
        old,
        locals,
        ctx.columns,
        ctx.table_name,
        ctx.params,
        ctx.default_text_search_config,
        ctx.select_into_resolver,
    )?;
    let Value::Composite(fields) = v else {
        return Ok(TriggerOutcome::Skip);
    };
    let named = |c: &ColumnSchema| fields.iter().find(|(n, _)| n.eq_ignore_ascii_case(&c.name));
    let values = if ctx.columns.iter().all(|c| named(c).is_some()) {
        ctx.columns
            .iter()
            .filter_map(|c| named(c).map(|(_, v)| v.clone()))
            .collect()
    } else {
        fields.into_iter().map(|(_, v)| v).collect()
    };
    Ok(TriggerOutcome::Row(Row::new(values)))
}

impl crate::Engine {
    /// The `pg_trigger_depth()` of a trigger this session fires now.
    pub(crate) fn firing_depth(&self) -> u32 {
        self.sess().trigger_depth.load(Relaxed) + 1
    }

    /// How many triggers the running statement is nested in.
    pub(crate) fn trigger_depth(&self) -> i32 {
        self.sess().trigger_depth.load(Relaxed) as i32
    }

    /// `run` one trigger deeper: a trigger's statements are nested in it.
    pub(crate) fn trigger_deeper<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        self.sess().trigger_depth.fetch_add(1, Relaxed);
        let out = run(self);
        self.sess().trigger_depth.fetch_sub(1, Relaxed);
        out
    }

    /// Run the SQL triggers queued during a write, after its row loop; past
    /// [`crate::MAX_TRIGGER_RECURSION`] deep a trigger cycle fails the query.
    pub(crate) fn execute_deferred_trigger_stmts(
        &mut self,
        deferred: Vec<DeferredEmbeddedStmt>,
        cancel: CancelToken<'_>,
    ) -> Result<(), EngineError> {
        self.trigger_deeper(|e| {
            (deferred.into_iter()).try_for_each(|d| {
                let _read = crate::replay_mode::running_as(d.reading);
                // a write put off by a body with no reader is analysed only
                // now; one a reader checked as it was put off passes again
                e.refuse_duplicate_names_in_body(&d.stmt)?;
                e.execute_deferred_one(&d.function, d.stmt, cancel)
                    .map(drop)
            })
        })
    }
}

/// The session's trigger depth set for as long as a body runs, then put back.
struct DepthGuard<'a>(&'a AtomicU32, u32);

impl<'a> DepthGuard<'a> {
    fn enter(at: &'a AtomicU32, depth: u32) -> Self {
        Self(at, at.swap(depth, Relaxed))
    }
}

impl Drop for DepthGuard<'_> {
    fn drop(&mut self) {
        self.0.store(self.1, Relaxed);
    }
}

/// `pg_trigger_depth()` as the depth the body's locals hold, when they hold one.
pub(super) fn depth_call(expr: &Expr, locals: &BTreeMap<String, Value>) -> Option<Expr> {
    let Expr::FunctionCall { name, args, .. } = expr else {
        return None;
    };
    if !args.is_empty() || !name.eq_ignore_ascii_case("pg_trigger_depth") {
        return None;
    }
    let v = locals.get(crate::plpgsql::TRIGGER_DEPTH)?;
    Some(value_to_literal_expr(&[], 0, v.clone()))
}

impl<'a> TgMeta<'a> {
    /// A row-level trigger `name` fired for `op`, `depth` triggers deep.
    pub(crate) const fn row(op: &'a str, name: &'a str, depth: u32) -> Self {
        Self {
            op,
            name,
            level: "ROW",
            depth,
        }
    }
}
