//! A `LANGUAGE sql` or simple PL/pgSQL function's body, read for the
//! expression or query a scalar call evaluates.

use super::*;

/// A call of `def` with `given` arguments where its signature takes
/// another number: PostgreSQL names the types it was called with, as no
/// function of this signature exists.
pub(super) fn arity_refused(
    def: &spg_storage::FunctionDef,
    args: &[Value<'_>],
    given: usize,
) -> Result<(), EvalError> {
    if given == args.len() {
        return Ok(());
    }
    let shown = |v: &Value<'_>| {
        v.data_type()
            .and_then(super::super::pg_typeof_name_for_datatype)
    };
    let sig: Vec<&str> = args.iter().map(|v| shown(v).unwrap_or("unknown")).collect();
    Err(EvalError::TypeMismatch {
        detail: format!(
            "function {}({}) does not exist{NO_FUNCTION_HINT}",
            def.name,
            sig.join(", ")
        ),
    })
}

/// The body as a query: one with its own FROM, or selecting several values.
pub(super) fn user_fn_body_query(
    def: &spg_storage::FunctionDef,
    path: crate::fn_body::reading::Path<'_>,
) -> Result<Option<spg_sql::ast::SelectStatement>, EvalError> {
    if !def.language.eq_ignore_ascii_case("sql") {
        return Ok(None);
    }
    let body = def.body.trim().trim_end_matches(';');
    let Ok(spg_sql::ast::Statement::Select(s)) =
        crate::fn_body::reading::parse_body(body, def, path)
    else {
        return Ok(None);
    };
    if s.from.is_none() && s.items.len() == 1 {
        return Ok(None);
    }
    Ok(Some(s))
}

/// The single expression a user function's body evaluates to.
pub(super) fn user_fn_body_expr(
    def: &spg_storage::FunctionDef,
    path: crate::fn_body::reading::Path<'_>,
) -> Result<Expr, EvalError> {
    let body = def.body.trim();
    let unsupported = |detail: &str| EvalError::TypeMismatch {
        detail: format!("function {:?}: {detail}", def.name),
    };
    // a body of no statement answers nothing for a routine of no result;
    // one declared to return a value is refused below, as PG refuses it
    let no_result =
        def.returns.trim().eq_ignore_ascii_case("void") || crate::procedure::is_procedure(def);
    if def.language.eq_ignore_ascii_case("sql") && body.trim_end_matches(';').trim().is_empty() {
        if no_result {
            return Ok(Expr::Literal(spg_sql::ast::Literal::Null));
        }
        return Err(EvalError::Raised {
            sqlstate: alloc::borrow::Cow::Borrowed("42P13"),
            message: format!(
                "return type mismatch in function declared to return {}\nDETAIL:  \
                 Function's final statement must be SELECT or INSERT/UPDATE/DELETE/MERGE \
                 RETURNING.",
                crate::system_catalog::canonical_arg_types(&def.returns)
            ),
        });
    }
    if def.language.eq_ignore_ascii_case("sql") {
        let stmt = crate::fn_body::reading::parse_body(body.trim_end_matches(';'), def, path)
            .map_err(|e| EvalError::TypeMismatch {
                detail: format!("function {:?} body does not parse: {e}", def.name),
            })?;
        let spg_sql::ast::Statement::Select(s) = stmt else {
            return Err(unsupported("a LANGUAGE sql body must be a SELECT"));
        };
        if s.items.len() != 1 {
            return Err(unsupported(
                "a LANGUAGE sql body must select exactly one value",
            ));
        }
        let spg_sql::ast::SelectItem::Expr { expr, .. } = &s.items[0] else {
            return Err(unsupported(
                "a LANGUAGE sql body must select a value, not `*`",
            ));
        };
        return Ok(expr.clone());
    }
    if def.language.eq_ignore_ascii_case("plpgsql") {
        let block = crate::fn_body::reading::parse_plpgsql(body, def, path).map_err(|e| {
            EvalError::TypeMismatch {
                detail: format!("function {:?} body does not parse: {e}", def.name),
            }
        })?;
        if !block.declarations.is_empty() {
            return Err(unsupported(
                "a plpgsql body with DECLARE is not supported in a scalar call yet",
            ));
        }
        if block.statements.len() == 1
            && let spg_sql::ast::PlPgSqlStmtKind::Return(spg_sql::ast::ReturnTarget::Expr(e)) =
                &block.statements[0].kind
        {
            return Ok(crate::plpgsql::labels::unqualify_params(def, e.clone()));
        }
        return Err(unsupported(
            "a scalar plpgsql call supports a body of a single `RETURN <expr>;` so far",
        ));
    }
    Err(unsupported(&format!(
        "LANGUAGE {} is not invocable",
        def.language
    )))
}

/// Refused when `def`'s body may not run for the calling session.
pub(super) fn body_refused(
    def: &spg_storage::FunctionDef,
    ctx: &EvalContext<'_>,
) -> Result<(), EvalError> {
    let own = ctx.catalog.and_then(|c| c.temp_name_for(""));
    crate::temp_numbers::body_refused(def, own.as_deref(), |sqlstate, message| EvalError::Raised {
        sqlstate,
        message,
    })
}
