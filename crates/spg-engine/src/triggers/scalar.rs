//! A plpgsql body run as a scalar function.

use super::*;

/// Run a plpgsql body as a scalar function: the interpreter the DO block and
/// triggers use, with no NEW / OLD, the arguments bound, and `RETURN <expr>`
/// evaluated. `Ok(None)` is a body that fell out of the bottom, an error for
/// a non-void function; the caller phrases it. A body that writes cannot run
/// here (expression evaluation holds the engine immutably): its writes are
/// refused, never dropped.
pub fn call_plpgsql_scalar<'a>(
    function: &str,
    block: &spg_sql::ast::PlPgSqlBlock,
    args: (&[String], &'a [Value<'static>]),
    default_text_search_config: Option<&'a str>,
    select_into_resolver: Option<&'a SelectIntoResolver<'a>>,
    for_query_resolver: Option<&'a ForQueryResolver<'a>>,
    set_sink: Option<&'a core::cell::RefCell<Vec<Vec<Value<'static>>>>>,
    notice_sink: Option<&'a NoticeSink>,
) -> Result<Option<Value<'static>>, TriggerError> {
    let (dts, into, query) = (
        default_text_search_config,
        select_into_resolver,
        for_query_resolver,
    );
    call_plpgsql_scalar_live(
        function,
        block,
        args,
        dts,
        into,
        query,
        set_sink,
        notice_sink,
        (None, None),
    )
}

/// [`call_plpgsql_scalar`], and with `live` the engine writable: writes run
/// as the body reaches them.
pub(crate) fn call_plpgsql_scalar_live<'a>(
    function: &str,
    block: &spg_sql::ast::PlPgSqlBlock,
    // each argument's name (empty when it has none) and value; `$n` is the
    // n-th value
    (arg_names, args): (&[String], &'a [Value<'static>]),
    default_text_search_config: Option<&'a str>,
    select_into_resolver: Option<&'a SelectIntoResolver<'a>>,
    for_query_resolver: Option<&'a ForQueryResolver<'a>>,
    // v7.39 (read01 round 66) — where `RETURN NEXT` / `RETURN QUERY` append.
    // `Some` when the function is SETOF; the caller reads the rows out of it.
    set_sink: Option<&'a core::cell::RefCell<Vec<Vec<Value<'static>>>>>,
    // see [`NoticeSink`]; the SELECT path passes `None` (immutable engine)
    notice_sink: Option<&'a NoticeSink>,
    // the engine writable, so writes run as the body reaches them; and
    // where the body is, for CONTEXT and GET DIAGNOSTICS
    (live, trace): (
        Option<(&'a WriteResolver<'a>, &'a dyn Fn(BlockSavepoint))>,
        Option<&'a super::Trace<'a>>,
    ),
) -> Result<Option<Value<'static>>, TriggerError> {
    let _stored = crate::replay_mode::running_stored();
    check_exception_conditions(function, block)?;
    let mut locals: BTreeMap<String, Value<'static>> = arg_names
        .iter()
        .zip(args)
        .filter(|(n, _)| !n.is_empty())
        .map(|(n, v)| (n.to_ascii_lowercase(), v.clone()))
        .collect();
    for (i, n) in arg_names.iter().enumerate() {
        let named = (!n.is_empty()).then(|| n.to_ascii_lowercase());
        for (k, other) in crate::plpgsql::alias_pairs(i, named.as_deref()) {
            locals.insert(k, Value::text(other));
        }
    }
    super::diagnostics::set_found(&mut locals, false);
    let empty_cols: &[ColumnSchema] = &[];
    // The DECLARE block runs AFTER the arguments are bound, so an initialiser
    // may reference them (`DECLARE y int := x * 2;`).
    super::declare_init::init_locals_from_declarations(
        &block.declarations,
        &mut locals,
        None,
        None,
        empty_cols,
        "",
        args,
        default_text_search_config,
        function,
        select_into_resolver,
        trace,
    )?;
    crate::plpgsql::labels::top(&mut locals, block);
    let ctx = BodyCtx {
        function,
        table_name: "",
        columns: empty_cols,
        params: args,
        default_text_search_config,
        is_after: false,
        select_into_resolver,
        notice_sink,
        for_query_resolver,
        set_sink,
        write_resolver: live.map(|l| l.0),
        savepoint: live.map(|l| l.1),
        trace,
        rows: core::cell::Cell::new(0),
    };
    let mut current_new: Option<Row> = None;
    let mut deferred: Vec<DeferredEmbeddedStmt> = Vec::new();
    let mut outcome = execute_stmts(
        &block.statements,
        &mut current_new,
        None,
        &mut locals,
        &ctx,
        &mut deferred,
    );
    // An EXCEPTION handler catches a RAISE, exactly as in a DO block.
    if let Err(err) = outcome {
        let mut handled = None;
        if !block.exception_handlers.is_empty() {
            let sqlstate = error_state(&err);
            for handler in &block.exception_handlers {
                let matches = handler
                    .conditions
                    .iter()
                    .any(|c| condition_matches(c, &sqlstate));
                if matches {
                    super::diagnostics::enter_handler(&mut locals, &err, ctx.trace);
                    handled = Some(execute_stmts(
                        &handler.body,
                        &mut current_new,
                        None,
                        &mut locals,
                        &ctx,
                        &mut deferred,
                    )?);
                    break;
                }
            }
        }
        match handled {
            Some(o) => outcome = Ok(o),
            None => return Err(err),
        }
    }
    if !deferred.is_empty() {
        return Err(TriggerError::UnsupportedConstruct {
            function: function.into(),
            detail: alloc::string::String::from(
                "a plpgsql function body that writes (INSERT / UPDATE / DELETE) \
                 cannot be called from an expression",
            ),
        });
    }
    let outcome = outcome.expect("error paths returned above");
    if let (BodyOutcome::FellThrough | BodyOutcome::Return(ReturnTarget::Null), Some(v)) =
        (&outcome, crate::plpgsql::out_value(&locals))
    {
        return Ok(Some(v));
    }
    match outcome {
        BodyOutcome::Return(ReturnTarget::Expr(e)) => {
            let v = eval_with_new_old_and_locals(
                &e,
                None,
                None,
                &locals,
                empty_cols,
                "",
                args,
                default_text_search_config,
                ctx.select_into_resolver,
            )
            .map_err(|cause| TriggerError::EvalFailed {
                function: function.into(),
                cause,
            })?;
            Ok(Some(v))
        }
        BodyOutcome::Return(ReturnTarget::Null) => Ok(Some(Value::Null)),
        BodyOutcome::Return(_) => Err(TriggerError::UnsupportedConstruct {
            function: function.into(),
            detail: alloc::string::String::from("RETURN NEW / OLD is only meaningful in a trigger"),
        }),
        _ => Ok(None),
    }
}
