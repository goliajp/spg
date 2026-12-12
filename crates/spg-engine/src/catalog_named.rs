//! A call written with its schema, `pg_catalog.f` above all: the parser
//! reads `pg_catalog.` off the name and marks the call, and PostgreSQL 18.6
//! names the call as written when nothing answers it, its cursor on the
//! schema.

use alloc::string::String;
use core::ops::ControlFlow;

use spg_sql::ast::{CallSyntax, Expr};
use spg_sql::namespace::{bare_of, is_qualified, schema_of};
use spg_storage::ColumnSchema;

use crate::eval::{EvalContext, EvalError};
use crate::{Engine, EngineError};

/// A call's name, lower case, `pg_catalog`'s key when written so. A
/// schema written quoted keeps its case: `"MySchema".f` is not `myschema.f`.
pub(crate) fn called_name(name: &str, syntax: CallSyntax) -> String {
    let lowered = match name.rsplit_once(spg_sql::namespace::SEP) {
        Some((schema, bare)) => {
            alloc::format!(
                "{schema}{}{}",
                spg_sql::namespace::SEP,
                bare.to_ascii_lowercase()
            )
        }
        None => name.to_ascii_lowercase(),
    };
    match syntax {
        CallSyntax::Catalog => spg_sql::namespace::written_relation_key("pg_catalog", &lowered),
        _ => lowered,
    }
}

/// Whether the interpreter evaluates the call: one a user function answers,
/// and one written `pg_catalog.f`, which its errors name so.
pub(crate) fn interpreted(
    name: &str,
    syntax: CallSyntax,
    args: &[Expr],
    ctx: &EvalContext<'_>,
) -> bool {
    syntax == CallSyntax::Catalog
        || crate::eval::functions::user_first::picks_user(name, syntax, args, ctx)
}

/// `e`, the error for a call no function answers, naming it `schema.f`.
pub(crate) fn named_as_written(e: EvalError, schema: &str) -> EvalError {
    match e {
        EvalError::TypeMismatch { detail }
            if detail.starts_with("function ")
                && !detail.starts_with(&alloc::format!("function {schema}."))
                && detail.contains(") does not exist") =>
        {
            let detail = detail.replacen("function ", &alloc::format!("function {schema}."), 1);
            EvalError::TypeMismatch { detail }
        }
        EvalError::WrongArity { name, types } => EvalError::WrongArity {
            name: alloc::format!("{schema}.{name}"),
            types,
        },
        other => other,
    }
}

fn as_written(e: EngineError, schema: &str) -> EngineError {
    match e {
        EngineError::Eval(e) => EngineError::Eval(named_as_written(e, schema)),
        other => other,
    }
}

impl Engine {
    /// The answer for a qualified call's name, `Continue` to go on judging
    /// it as written: `pg_catalog.f` is judged as the built-in `f`, a schema that
    /// does not exist is refused, and a name no user function or aggregate
    /// answers is judged as the built-in it reaches, where it reaches one.
    pub(crate) fn unresolved_qualified(
        &self,
        lowered: &str,
        args: &[Expr],
        cols: &[ColumnSchema],
        rows: &[(String, String)],
    ) -> ControlFlow<Option<EngineError>> {
        if !is_qualified(lowered) {
            return ControlFlow::Continue(());
        }
        let cat = self.active_catalog();
        let schema = schema_of(lowered);
        if schema == "pg_catalog" {
            return ControlFlow::Break(
                self.unresolved_call_in(bare_of(lowered), args, cols, rows)
                    .map(|e| as_written(e, schema)),
            );
        }
        if !cat.schema_exists(schema) {
            return ControlFlow::Break(Some(crate::schema_acl::schema_missing(schema)));
        }
        if cat.functions_on_path(lowered).is_empty()
            && cat.aggregates_on_path(lowered).is_empty()
            && cat.schema_reaches_builtins(schema)
        {
            return ControlFlow::Break(
                self.unresolved_call_in(bare_of(lowered), args, cols, rows)
                    .map(|e| as_written(e, schema)),
            );
        }
        ControlFlow::Continue(())
    }
}
