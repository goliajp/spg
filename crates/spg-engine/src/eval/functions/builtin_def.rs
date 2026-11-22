//! `pg_get_functiondef` of a built-in function, written from its row in
//! `pg_proc` as PostgreSQL 18.6 writes it: the attribute line names only
//! what differs from a new function's defaults, and the body is the SQL
//! body, the symbol in a C library, or the internal name.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::Value;

use super::{EvalContext, EvalError};

/// The definition of the built-in `oid`; `None` for an oid that is none.
pub(super) fn definition(oid: i64, ctx: &EvalContext<'_>) -> Option<Result<String, EvalError>> {
    let cat = ctx.catalog?;
    let row = crate::system_catalog::builtin_proc::row_of(cat, oid)?;
    let schema = crate::system_catalog::builtin_proc::pg_proc_schema();
    let col = |name: &str| {
        let i = schema
            .iter()
            .position(|c| c.name == name)
            .expect("a pg_proc column");
        &row.values[i]
    };
    let text = |name: &str| match col(name) {
        Value::Text(s) => String::from(s.as_ref()),
        _ => String::new(),
    };
    let flag = |name: &str| matches!(col(name), Value::Bool(true));
    let char1 = |name: &str| match col(name) {
        Value::Char1(c) => *c,
        _ => 0,
    };
    let name = text("proname");
    if char1("prokind") == b'a' {
        return Some(Err(EvalError::TypeMismatch {
            detail: alloc::format!("\"{name}\" is an aggregate function"),
        }));
    }
    let schema_name = match col("pronamespace") {
        Value::BigInt(ns) => crate::system_catalog::schema_name_for_oid(cat, *ns)?,
        _ => return None,
    };
    let lang = match col("prolang") {
        Value::BigInt(13) => "c",
        Value::BigInt(14) => "sql",
        _ => "internal",
    };
    let oid_arg = [Value::BigInt(oid)];
    let told = |part| match super::function_text::answer(part, &oid_arg, ctx) {
        Value::Text(s) => String::from(s.as_ref()),
        _ => String::new(),
    };
    let mut out = alloc::format!(
        "CREATE OR REPLACE {} {}.{}({})\n",
        if char1("prokind") == b'p' {
            "PROCEDURE"
        } else {
            "FUNCTION"
        },
        spg_sql::keywords::quote(&schema_name),
        spg_sql::keywords::quote(&name),
        told("pg_get_function_arguments"),
    );
    if char1("prokind") != b'p' {
        out.push_str(&alloc::format!(
            " RETURNS {}\n",
            told("pg_get_function_result")
        ));
    }
    out.push_str(&alloc::format!(" LANGUAGE {lang}\n"));
    let words = attribute_words(&col, &flag, &char1, lang);
    if !words.is_empty() {
        out.push_str(&alloc::format!(" {}\n", words.join(" ")));
    }
    match crate::system_catalog::proc_extra::of(oid).and_then(|e| e.7) {
        Some(body) => out.push_str(&alloc::format!("{body}\n")),
        None if lang == "c" => out.push_str(&alloc::format!(
            "AS '{}', $function${}$function$\n",
            text("probin"),
            text("prosrc")
        )),
        None => out.push_str(&alloc::format!(
            "AS $function${}$function$\n",
            text("prosrc")
        )),
    }
    Some(Ok(out))
}

/// The attribute words, in PostgreSQL's order, that differ from a new
/// function's defaults: VOLATILE, PARALLEL UNSAFE, a cost of 1 for an
/// internal or C function and 100 for another, 1000 rows for a set.
fn attribute_words<'r>(
    col: &impl Fn(&str) -> &'r Value<'static>,
    flag: &impl Fn(&str) -> bool,
    char1: &impl Fn(&str) -> u8,
    lang: &str,
) -> Vec<String> {
    let real = |name: &str| match col(name) {
        Value::Real(r) => f64::from(*r),
        _ => 0.0,
    };
    let mut words: Vec<String> = Vec::new();
    let mut say = |w: &str| words.push(String::from(w));
    if char1("prokind") == b'w' {
        say("WINDOW");
    }
    match char1("provolatile") {
        b'i' => say("IMMUTABLE"),
        b's' => say("STABLE"),
        _ => {}
    }
    match char1("proparallel") {
        b's' => say("PARALLEL SAFE"),
        b'r' => say("PARALLEL RESTRICTED"),
        _ => {}
    }
    if flag("proisstrict") {
        say("STRICT");
    }
    if flag("prosecdef") {
        say("SECURITY DEFINER");
    }
    if flag("proleakproof") {
        say("LEAKPROOF");
    }
    let default_cost = if matches!(lang, "internal" | "c") {
        1.0
    } else {
        100.0
    };
    if real("procost") != default_cost {
        words.push(alloc::format!("COST {}", real("procost")));
    }
    if flag("proretset") && real("prorows") != 1000.0 {
        words.push(alloc::format!("ROWS {}", real("prorows")));
    }
    if let Value::RegProc(support, shown) = col("prosupport")
        && *support != 0
    {
        words.push(alloc::format!("SUPPORT {shown}"));
    }
    words
}
