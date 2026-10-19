//! Firing one row-level trigger: its TG_* variables, DECLARE block and
//! body, with NEW and OLD in scope.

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
        None,
    )
}

/// [`fire_row_trigger`], with the body's queries run by `reader`.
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
    reader: Option<&crate::trigger_reads::TriggerReader>,
) -> Result<(TriggerOutcome, Vec<DeferredEmbeddedStmt>), TriggerError> {
    let name = function.name.as_str();
    let into = reader.map(|r| move |s: &spg_sql::ast::Statement| r.select_into(name, s));
    let query = reader.map(|r| move |s: &spg_sql::ast::Statement| r.for_query(name, s));
    let into: Option<&SelectIntoResolver<'_>> = into.as_ref().map(|f| f as _);
    let query: Option<&ForQueryResolver<'_>> = query.as_ref().map(|f| f as _);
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
    let block = spg_sql::parse_function_body(&function.body).map_err(|e| {
        TriggerError::UnparseableBody {
            function: function.name.clone(),
            detail: format!("{e}"),
        }
    })?;
    // v7.12.6 — initialise local variable scope from the DECLARE
    // block. Each init expr (if any) evaluates against the
    // so-far-bound scope + the NEW/OLD context, so later DECLAREs
    // can reference earlier ones.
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
    let label = crate::plpgsql::routine_label(function);
    use crate::plpgsql::conflicts::{Conflicts, IsVariable};
    let find = reader.map(|r| move |s: &_, v: &IsVariable<'_>| r.conflicts(s, v));
    let find: Option<&Conflicts<'_>> = find.as_ref().map(|f| f as _);
    let trace = Trace {
        conflicts: find,
        ..Trace::new(&label)
    };
    // the error names where in the function it happened
    let framed = |e: TriggerError| {
        let cause = crate::plpgsql::errors::into_eval_error(e);
        let cause = crate::plpgsql::errors::with_frame(cause, &trace);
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
        Some(&trace),
    )
    .map_err(framed)?;
    let mut current_new = new_row;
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
        // A trigger function is not set-returning.
        set_sink: None,
        write_resolver: None,
        savepoint: None,
        trace: Some(&trace),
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
        // default is `RETURN NULL`; we mirror — the BEFORE
        // trigger then skips the row.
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
