//! `pg_get_function_arguments`, `pg_get_function_identity_arguments` and
//! `pg_get_function_result`, the pieces pg_dump builds a function from:
//! a user function's as `pg_get_functiondef` spells them (OUT stays
//! listed), an aggregate's, and a built-in's as PostgreSQL 18.6 gives them.

use super::*;
use crate::system_catalog::builtin_signatures::{self, Part};

pub(super) fn answer(name: &str, args: &[Value<'_>], ctx: &EvalContext<'_>) -> Value<'static> {
    let (Some(cat), Some(oid)) = (ctx.catalog, oid_arg(args.first())) else {
        return Value::Null;
    };
    let part = match name {
        "pg_get_function_arguments" => Part::Arguments,
        "pg_get_function_identity_arguments" => Part::Identity,
        _ => Part::Result,
    };
    if let Some(a) = crate::system_catalog::aggregate_for_oid(cat, oid) {
        return Value::text(match part {
            Part::Result => crate::system_catalog::aggregate_result(cat, a),
            _ => crate::system_catalog::aggregate_arguments(a),
        });
    }
    if let Some((_, args, result, _)) = crate::system_catalog::extension_procs::by_oid(cat, oid) {
        return Value::text(if part == Part::Result { result } else { args });
    }
    let Some(f) = crate::system_catalog::user_function_for_oid(cat, oid) else {
        return builtin_signatures::value(oid, part);
    };
    // a procedure returns nothing, and has no result to show
    if part == Part::Result && crate::procedure::is_procedure(f) {
        return Value::Null;
    }
    if part == Part::Result {
        return Value::text(crate::system_catalog::function_result_type(cat, f));
    }
    let list = crate::system_catalog::function_argument_list(cat, f);
    Value::text(match part {
        Part::Arguments => crate::routine_defaults::listed_with_defaults(f, &list),
        _ => list,
    })
}

/// `pg_get_function_sqlbody`: a built-in's stored SQL body, or a user
/// routine's SQL-standard one; NULL for a body written as a string.
pub(super) fn sql_body(oid: Option<i64>, ctx: &EvalContext<'_>) -> Value<'static> {
    let Some(oid) = oid else {
        return Value::Null;
    };
    if let Some(body) = crate::system_catalog::proc_extra::of(oid).and_then(|e| e.7) {
        return Value::text(String::from(body));
    }
    ctx.catalog
        .and_then(|cat| {
            let f = crate::system_catalog::user_function_for_oid(cat, oid)?;
            crate::ddl::routine_text::sql_body(cat, f, super::public_hidden_in(ctx))
        })
        .map_or(Value::Null, Value::text)
}
