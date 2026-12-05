//! The calls PostgreSQL 18.6 has no function for because of an argument's
//! type: a json function given a text or jsonb (`function
//! jsonb_array_elements(text) does not exist`), and `generate_series` given
//! nothing but untyped bounds, which fit every overload alike. A literal
//! not yet typed is read as the type the function takes.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, SelectStatement};
use spg_storage::{Catalog, ColumnSchema};

use crate::EngineError;
use crate::eval::{EvalError, NO_FUNCTION_HINT};
use crate::select::static_arg_type;

/// The functions declared over `json` alone and over `jsonb` alone.
const JSON: &[&str] = &[
    "json_array_element",
    "json_array_element_text",
    "json_array_elements",
    "json_array_elements_text",
    "json_array_length",
    "json_each",
    "json_each_text",
    "json_extract_path",
    "json_extract_path_text",
    "json_object_field",
    "json_object_field_text",
    "json_object_keys",
    "json_strip_nulls",
    "json_to_record",
    "json_to_recordset",
    "json_typeof",
];
const JSONB: &[&str] = &[
    "jsonb_array_element",
    "jsonb_array_element_text",
    "jsonb_array_elements",
    "jsonb_array_elements_text",
    "jsonb_array_length",
    "jsonb_concat",
    "jsonb_contained",
    "jsonb_contains",
    "jsonb_delete",
    "jsonb_delete_path",
    "jsonb_each",
    "jsonb_each_text",
    "jsonb_exists",
    "jsonb_exists_all",
    "jsonb_exists_any",
    "jsonb_extract_path",
    "jsonb_extract_path_text",
    "jsonb_insert",
    "jsonb_object_field",
    "jsonb_object_field_text",
    "jsonb_object_keys",
    "jsonb_path_exists",
    "jsonb_path_match",
    "jsonb_path_query",
    "jsonb_path_query_array",
    "jsonb_path_query_first",
    "jsonb_pretty",
    "jsonb_set",
    "jsonb_set_lax",
    "jsonb_strip_nulls",
    "jsonb_to_record",
    "jsonb_to_recordset",
    "jsonb_typeof",
];

/// Whether `ty`, the type of `name`'s first argument, has an overload.
fn fits(name: &str, ty: &str) -> bool {
    let wants = if JSON.binary_search(&name).is_ok() {
        "json"
    } else if JSONB.binary_search(&name).is_ok() {
        "jsonb"
    } else {
        return true;
    };
    ty == wants || ty == "unknown"
}

/// The refusal of `name(args)`, its arguments typed by `cols`, when a json
/// function's first argument is of a type no overload takes, or when
/// `generate_series`' bounds are both untyped. Only when every argument's
/// type is known, which the message names; a MySQL session's json functions
/// are its own.
pub(crate) fn refuse(
    name: &str,
    args: &[Expr],
    cols: &[ColumnSchema],
    mysql: bool,
) -> Option<EngineError> {
    if mysql || !refusable(name) {
        return None;
    }
    let types: Vec<String> = args
        .iter()
        .map(|a| arg_type(a, cols))
        .collect::<Option<_>>()?;
    // two untyped bounds fit every overload alike
    if name == "generate_series" && types.iter().take(2).all(|t| t == "unknown") {
        return Some(EngineError::Eval(EvalError::TypeMismatch {
            detail: alloc::format!(
                "function {name}({}) is not unique\nHINT:  Could not choose a best candidate \
                 function. You might need to add explicit type casts.",
                types.join(", ")
            ),
        }));
    }
    if types.first().is_none_or(|t| fits(name, t)) {
        return None;
    }
    Some(EngineError::Eval(EvalError::TypeMismatch {
        detail: alloc::format!(
            "function {name}({}) does not exist{NO_FUNCTION_HINT}",
            types.join(", ")
        ),
    }))
}

/// [`refuse`] for the calls a SELECT's FROM makes, their arguments typed by
/// the columns of the relations it names.
pub(crate) fn refuse_from(
    cat: &Catalog,
    stmt: &SelectStatement,
    mysql: bool,
) -> Result<(), EngineError> {
    let mut calls: Vec<(&str, &[Expr])> = Vec::new();
    collect(stmt, &mut calls);
    // the columns are asked for only when a call needs them
    if !calls.iter().any(|(name, _)| refusable(name)) {
        return Ok(());
    }
    let cols = crate::select::from_columns(cat, stmt);
    let cols = crate::describe::columns::copied(stmt, &cols, cat);
    match calls
        .iter()
        .find_map(|(name, args)| refuse(name, args, &cols, mysql))
    {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// The calls `stmt`'s FROM items make, a LATERAL subquery's included: the
/// parser makes one of a call that reads an earlier item.
fn collect<'a>(stmt: &'a SelectStatement, calls: &mut Vec<(&'a str, &'a [Expr])>) {
    let Some(from) = &stmt.from else {
        return;
    };
    for t in core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table)) {
        if let Some((name, arg)) = &t.jsonb_each_text_arg {
            calls.push((name, core::slice::from_ref(arg)));
        }
        if let Some(call) = &t.table_fn_call {
            calls.push((&call.0, &call.1));
        }
        if let Some(args) = &t.generate_series_args {
            calls.push(("generate_series", args));
        }
        // a FROM item read through `unnest`
        if let Some(Expr::FunctionCall { name, args, .. }) = t.unnest_expr.as_deref() {
            calls.push((name, args));
        }
        // a subquery's names are the outer FROM's only when it reads no
        // relation of its own
        let Some(sub) = &t.lateral_subquery else {
            continue;
        };
        let reads_none = sub.from.as_ref().is_some_and(|f| {
            core::iter::once(&f.primary)
                .chain(f.joins.iter().map(|j| &j.table))
                .all(no_relation)
        });
        if reads_none {
            collect(sub, calls);
        }
    }
}

/// Whether a FROM item is a call rather than a relation.
fn no_relation(t: &spg_sql::ast::TableRef) -> bool {
    t.unnest_expr.is_some()
        || t.jsonb_each_text_arg.is_some()
        || t.table_fn_call.is_some()
        || t.generate_series_args.is_some()
        || t.lateral_subquery.is_some()
}

/// The type of an argument, a cast to json, jsonb or text and a json
/// constructor's call included.
fn arg_type(arg: &Expr, cols: &[ColumnSchema]) -> Option<String> {
    let ty = match arg {
        Expr::Cast { target, .. } => match target {
            CastTarget::Json => "json",
            CastTarget::Jsonb => "jsonb",
            CastTarget::Text => "text",
            _ => return None,
        },
        Expr::FunctionCall { name, .. } => match name.to_ascii_lowercase().as_str() {
            "to_json" | "array_to_json" | "row_to_json" | "json_build_array"
            | "json_build_object" | "json_object" => "json",
            "to_jsonb" | "jsonb_build_array" | "jsonb_build_object" | "jsonb_object" => "jsonb",
            _ => return None,
        },
        _ => return static_arg_type(arg, cols),
    };
    Some(String::from(ty))
}

/// Whether an argument of `name` can be refused here.
fn refusable(name: &str) -> bool {
    name == "generate_series"
        || JSON.binary_search(&name).is_ok()
        || JSONB.binary_search(&name).is_ok()
}
