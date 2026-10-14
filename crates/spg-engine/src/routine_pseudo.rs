//! The pseudo-types a routine's signature may name, as PostgreSQL 18.6
//! decides when it makes one: an `internal` or polymorphic result needs an
//! input of its kind, and then the language takes only the pseudo-types it
//! can pass (SQL: polymorphic arguments; `void`, `record` and polymorphic
//! results; PL/pgSQL also `record` arguments and trigger results).

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CreateFunctionStatement, FunctionArgMode, FunctionArgType, FunctionReturn};

use crate::EngineError;

const PSEUDO: &[&str] = &[
    "any",
    "cstring",
    "internal",
    "language_handler",
    "fdw_handler",
    "index_am_handler",
    "tsm_handler",
    "table_am_handler",
    "record",
    "trigger",
    "event_trigger",
    "void",
    "unknown",
    "pg_ddl_command",
];

const ANY_FAMILY: &[&str] = &[
    "anyelement",
    "anyarray",
    "anynonarray",
    "anyenum",
    "anyrange",
    "anymultirange",
];

const COMPATIBLE_FAMILY: &[&str] = &[
    "anycompatible",
    "anycompatiblearray",
    "anycompatiblenonarray",
    "anycompatiblerange",
    "anycompatiblemultirange",
];

fn polymorphic(t: &str) -> bool {
    ANY_FAMILY.contains(&t) || COMPATIBLE_FAMILY.contains(&t)
}

pub(crate) fn pseudo(t: &str) -> bool {
    PSEUDO.contains(&t) || polymorphic(t)
}

/// A type as messages name it: `"any"` is quoted, being a keyword.
fn shown(t: &str) -> Cow<'_, str> {
    if t == "any" {
        Cow::Borrowed("\"any\"")
    } else {
        Cow::Borrowed(t)
    }
}

fn raised(sqlstate: &'static str, message: String) -> EngineError {
    EngineError::Raised {
        sqlstate: Cow::Borrowed(sqlstate),
        message,
    }
}

/// A type written in a signature, lowercased and without `pg_catalog.`.
fn written(raw: &str) -> String {
    let t = raw.trim().to_ascii_lowercase();
    String::from(t.strip_prefix("pg_catalog.").unwrap_or(&t))
}

/// The types a `RETURNS` clause names: `SETOF t` is `t`, `TABLE (…)` its
/// columns' types.
fn returned(r: &FunctionReturn) -> Vec<String> {
    match r {
        FunctionReturn::Trigger => alloc::vec![String::from("trigger")],
        FunctionReturn::Void => alloc::vec![String::from("void")],
        FunctionReturn::Other(raw) => {
            let raw = raw.trim();
            if let Some(cols) = raw
                .strip_prefix("TABLE")
                .and_then(|c| c.trim().strip_prefix('('))
                .and_then(|c| c.strip_suffix(')'))
            {
                return cols
                    .split(',')
                    .filter_map(|c| c.trim().split_once(char::is_whitespace))
                    .map(|(_, t)| written(t))
                    .collect();
            }
            let t = raw
                .get(..6)
                .filter(|p| p.eq_ignore_ascii_case("setof "))
                .map_or(raw, |_| &raw[6..]);
            alloc::vec![written(t)]
        }
        FunctionReturn::Type(_) | FunctionReturn::Procedure => Vec::new(),
    }
}

/// The type a `RETURNS` clause declares: `TABLE (…)` is `record`.
fn declared(r: &FunctionReturn) -> Option<String> {
    match r {
        FunctionReturn::Other(raw) if raw.trim_start().starts_with("TABLE") => {
            Some(String::from("record"))
        }
        _ => returned(r).into_iter().next(),
    }
}

/// Refuse a signature naming a pseudo-type PostgreSQL would not take here.
pub(crate) fn check(s: &CreateFunctionStatement) -> Result<(), EngineError> {
    let raw = |ty: &FunctionArgType| match ty {
        FunctionArgType::Raw(r) => Some(written(r)),
        FunctionArgType::Typed(_) => None,
    };
    let inputs: Vec<String> = s
        .args
        .iter()
        .filter(|a| a.mode != FunctionArgMode::Out)
        .filter_map(|a| raw(&a.ty))
        .collect();
    let outs = s
        .args
        .iter()
        .filter(|a| matches!(a.mode, FunctionArgMode::Out | FunctionArgMode::InOut))
        .filter_map(|a| raw(&a.ty));
    let results: Vec<String> = returned(&s.returns).into_iter().chain(outs).collect();
    if results.iter().any(|t| t == "internal") && !inputs.iter().any(|t| t == "internal") {
        return Err(raised(
            "42P13",
            String::from(
                "unsafe use of pseudo-type \"internal\"\nDETAIL:  A result of type internal requires at least one input of type internal.",
            ),
        ));
    }
    if let FunctionReturn::Other(_) = &s.returns
        && let Some(r) = declared(&s.returns)
    {
        for (family, others) in [
            (
                ANY_FAMILY,
                "anyelement, anyarray, anynonarray, anyenum, anyrange, or anymultirange",
            ),
            (
                COMPATIBLE_FAMILY,
                "anycompatible, anycompatiblearray, anycompatiblenonarray, anycompatiblerange, or anycompatiblemultirange",
            ),
        ] {
            // a range result has a rule of its own
            let ranged = r.ends_with("range");
            if family.contains(&r.as_str())
                && !ranged
                && !inputs.iter().any(|t| family.contains(&t.as_str()))
            {
                return Err(raised(
                    "42P13",
                    alloc::format!(
                        "cannot determine result data type\nDETAIL:  A result of type {r} requires at least one input of type {others}."
                    ),
                ));
            }
        }
    }
    let (sql, plpgsql) = (
        s.language.eq_ignore_ascii_case("sql"),
        s.language.eq_ignore_ascii_case("plpgsql"),
    );
    // the result is judged before the arguments
    let result = declared(&s.returns)
        .filter(|r| pseudo(r) && !polymorphic(r) && !matches!(r.as_str(), "void" | "record"));
    if let Some(r) = result.as_ref().filter(|_| sql) {
        return Err(raised(
            "42P13",
            alloc::format!("SQL functions cannot return type {}", shown(r)),
        ));
    }
    if let Some(r) =
        result.filter(|r| plpgsql && !matches!(r.as_str(), "trigger" | "event_trigger"))
    {
        return Err(raised(
            "0A000",
            alloc::format!("PL/pgSQL functions cannot return type {}", shown(&r)),
        ));
    }
    for t in &inputs {
        if !pseudo(t) || polymorphic(t) {
            continue;
        }
        if sql {
            return Err(raised(
                "42P13",
                alloc::format!("SQL functions cannot have arguments of type {}", shown(t)),
            ));
        }
        if plpgsql && t != "record" {
            return Err(raised(
                "0A000",
                alloc::format!("PL/pgSQL functions cannot accept type {}", shown(t)),
            ));
        }
    }
    Ok(())
}
