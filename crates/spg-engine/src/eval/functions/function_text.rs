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
    if part == Part::Result {
        return Value::text(crate::system_catalog::function_result_type(cat, f));
    }
    let list = crate::system_catalog::function_argument_list(cat, f);
    Value::text(match part {
        Part::Arguments => crate::routine_defaults::listed_with_defaults(f, &list),
        _ => list,
    })
}
