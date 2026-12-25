//! What makes two functions the same function.
//!
//! PostgreSQL identifies a function by its name and the types of its input arguments — IN, INOUT
//! and VARIADIC; an OUT argument is part of the result, not the signature. Each type is the type
//! itself: `int[]` is not `int`, `varchar` is not `text`, `s1.mood` is not `mood`. A call matches
//! more loosely (a `varchar` argument takes a `text` value), which is
//! [`crate::function_arg_types`]; this is identity.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::FunctionDef;

use spg_sql::parser::is_multiword_type_phrase;

/// The input arguments' types, by PostgreSQL's name for each.
#[must_use]
pub fn identity_types(args_repr: &str) -> Vec<String> {
    split_args(args_repr)
        .into_iter()
        .filter_map(|part| match argument(part) {
            (Some(mode), ..) if mode.eq_ignore_ascii_case("out") => None,
            (_, _, ty) => Some(identity_type_name(&ty)),
        })
        .collect()
}

/// One argument's mode, name and type, as written.
pub(crate) fn argument(part: &str) -> (Option<&str>, Option<&str>, String) {
    let mut words: Vec<&str> = part.split_whitespace().collect();
    let modes = ["in", "out", "inout", "variadic"];
    let is_mode = |w: &&&str| modes.iter().any(|m| w.eq_ignore_ascii_case(m));
    let mode = words.first().filter(is_mode).copied();
    if mode.is_some() {
        words.remove(0);
    }
    let whole = words.join(" ");
    if words.len() >= 2 && !is_multiword_type_phrase(&strip(&whole)) {
        (mode, Some(words[0]), words[1..].join(" "))
    } else {
        (mode, None, whole)
    }
}

/// The arguments a call passes: `args_repr` without its OUT arguments,
/// which are part of the result.
#[must_use]
pub fn input_args(args_repr: &str) -> String {
    let kept: Vec<&str> = split_args(args_repr)
        .into_iter()
        .filter(|p| {
            !p.split_whitespace()
                .next()
                .is_some_and(|w| w.eq_ignore_ascii_case("out"))
        })
        .map(str::trim)
        .collect();
    alloc::format!("({})", kept.join(", "))
}

/// `varchar(10)[]` → `varchar` and `[]`: the modifier goes (PostgreSQL
/// drops it from a signature), the array dimensions stay.
fn strip(ty: &str) -> String {
    let t = ty.trim().to_ascii_lowercase();
    let dims = t.matches("[]").count();
    let base = t.trim_end_matches("[]").trim();
    let base = base.split_once('(').map_or(base, |(b, _)| b).trim();
    let mut out = String::from(base);
    for _ in 0..dims {
        out.push_str("[]");
    }
    out
}

/// One argument type, by PostgreSQL's internal name for a built-in one;
/// any other type as written (a user type arrives already resolved).
#[must_use]
pub fn identity_type_name(ty: &str) -> String {
    let t = strip(ty);
    let dims = t.matches("[]").count();
    let base = t.trim_end_matches("[]");
    let named = match base {
        "int" | "integer" | "int4" => "int4",
        "bigint" | "int8" => "int8",
        "smallint" | "int2" => "int2",
        "real" | "float4" => "float4",
        "float" | "double precision" | "float8" => "float8",
        "decimal" | "numeric" => "numeric",
        "bool" | "boolean" => "bool",
        "character varying" | "varchar" => "varchar",
        "character" | "char" | "bpchar" => "bpchar",
        "timestamp with time zone" | "timestamptz" => "timestamptz",
        "timestamp" | "timestamp without time zone" => "timestamp",
        "time with time zone" | "timetz" => "timetz",
        "time" | "time without time zone" => "time",
        "bit varying" | "varbit" => "varbit",
        other => other,
    };
    let mut out = String::from(named);
    for _ in 0..dims {
        out.push_str("[]");
    }
    out
}

/// `(a int, b numeric(10,2))` → `["a int", "b numeric(10,2)"]`: commas
/// inside a type modifier do not separate arguments.
pub(crate) fn split_args(args_repr: &str) -> Vec<&str> {
    let inner = args_repr.trim();
    let inner = inner.strip_prefix('(').unwrap_or(inner);
    let inner = inner.strip_suffix(')').unwrap_or(inner);
    let mut parts = Vec::new();
    let (mut depth, mut start) = (0usize, 0usize);
    for (i, c) in inner.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(&inner[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&inner[start..]);
    parts.retain(|p| !p.trim().is_empty());
    parts
}

/// Which catalogued function does a persisted ACL key refer to? The key
/// was computed by whichever formula was current when the image
/// was written, and the multi-word fix changed that formula for bare
/// types like `double precision`. A miss therefore does NOT mean "no
/// such function": an older image's key would land nowhere and its owner
/// and grants would be dropped in silence. Exact match first, then the
/// pre-fix formula.
#[must_use]
pub fn resolve_stored_function_key(
    functions: &BTreeMap<String, FunctionDef>,
    stored: &str,
) -> Option<String> {
    if functions.contains_key(stored) {
        return Some(stored.to_string());
    }
    functions
        .values()
        .find(|f| {
            function_signature_key_v110(&f.name, &f.args_repr) == stored
                || function_signature_key_legacy(&f.name, &f.args_repr) == stored
        })
        .map(|f| function_signature_key(&f.name, &f.args_repr))
}

/// v7.39 (round 315, V19) — the signature key as computed BEFORE the
/// multi-word fix, used only to recognise what an older image wrote.
///
/// The function catalogue recomputes its keys from the stored name and
/// argument text on load, so it needs no migration. The ACL block does
/// not: it persists the computed key as a string and matches on it. A
/// key that changed shape would simply fail to match, and the owner and
/// grants would be dropped without a word — so the loader falls back to
/// this when the stored key finds nothing.
#[must_use]
pub fn function_signature_key_legacy(name: &str, args_repr: &str) -> String {
    let inner = args_repr
        .trim()
        .trim_start_matches('(')
        .trim_end_matches(')');
    let types: Vec<String> = if inner.trim().is_empty() {
        Vec::new()
    } else {
        inner
            .split(',')
            .map(|part| {
                let mut words: Vec<&str> = part.split_whitespace().collect();
                if !words.is_empty()
                    && (words[0].eq_ignore_ascii_case("OUT")
                        || words[0].eq_ignore_ascii_case("INOUT"))
                {
                    words.remove(0);
                }
                let ty = if words.len() >= 2 {
                    words[1..].join(" ")
                } else {
                    words.first().map_or(String::new(), |w| (*w).to_string())
                };
                crate::normalize_type_name(&ty)
            })
            .collect()
    };
    format!("{}({})", name.to_ascii_lowercase(), types.join(","))
}

/// A function's identity: its name and the types of its IN, INOUT and
/// VARIADIC arguments, each by PostgreSQL's own name for it (see
/// [`identity_types`]). Two functions PostgreSQL tells apart —
/// `f(int)` and `f(int[])`, `f(text)` and `f(varchar)` — key apart.
pub fn function_signature_key(name: &str, args_repr: &str) -> String {
    let types = identity_types(args_repr);
    format!("{}({})", name.to_ascii_lowercase(), types.join(","))
}

/// The key of the function a trigger names: the overload without arguments.
#[must_use]
pub fn trigger_function_key(name: &str) -> String {
    function_signature_key(name, "()")
}

/// The key FILE_VERSION 110 and earlier gave a function: the argument
/// types as a call matches them, which folds the character types into one
/// and counts OUT arguments. Only for reading what such an image wrote.
pub fn function_signature_key_v110(name: &str, args_repr: &str) -> String {
    let types = crate::function_arg_types(args_repr);
    format!("{}({})", name.to_ascii_lowercase(), types.join(","))
}

impl crate::Catalog {
    /// An image from before 111 numbered each function under the key it
    /// had then (see [`crate::function_signature_key_v110`]); move each
    /// number to the function's key now.
    pub(crate) fn rekey_function_oids(&mut self) {
        let moves: Vec<(String, String)> = self
            .functions
            .iter()
            .map(|(key, f)| {
                (
                    crate::function_signature_key_v110(&f.name, &f.args_repr),
                    key.clone(),
                )
            })
            .filter(|(old, new)| old != new)
            .collect();
        for (old, new) in moves {
            if self.oid_of(crate::OidClass::Function, &new).is_none() {
                self.move_oid(crate::OidClass::Function, &old, &new);
            }
        }
    }

    /// The functions in the order the binaries before 111 kept them, by
    /// their key then; an image from before 108 numbered them in it.
    #[must_use]
    pub fn functions_in_v110_order(&self) -> Vec<String> {
        let mut keys: Vec<(String, String)> = self
            .functions
            .iter()
            .map(|(key, f)| {
                (
                    crate::function_signature_key_v110(&f.name, &f.args_repr),
                    key.clone(),
                )
            })
            .collect();
        keys.sort();
        keys.into_iter().map(|(_, key)| key).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{identity_types, trigger_function_key};

    #[test]
    fn a_trigger_names_the_overload_without_arguments() {
        assert_eq!(trigger_function_key("app\0TF"), "app\0tf()");
        assert_eq!(trigger_function_key("db\0app\0t.f"), "db\0app\0t.f()");
    }

    #[test]
    fn identity_is_postgresqls() {
        for (args, want) in [
            ("()", ""),
            ("(int)", "int4"),
            ("(x integer)", "int4"),
            ("(INT[])", "int4[]"),
            ("(a integer[][])", "int4[][]"),
            ("(varchar)", "varchar"),
            ("(x character varying(10))", "varchar"),
            ("(text)", "text"),
            ("(double precision)", "float8"),
            ("(x double precision)", "float8"),
            ("(numeric(10,2), text)", "numeric,text"),
            ("(a varchar(10), OUT b int)", "varchar"),
            ("(INOUT a int, VARIADIC b text[])", "int4,text[]"),
            ("(s1.mood)", "s1.mood"),
            ("(OUT a int, OUT b text)", ""),
            ("(x s1.mood[])", "s1.mood[]"),
        ] {
            assert_eq!(identity_types(args).join(","), want, "{args}");
        }
    }

    /// An image from 108 to 110 numbered its functions under the key those
    /// binaries gave them; loading it moves each number to the key now.
    #[test]
    fn an_older_images_function_numbers_follow_the_new_keys() {
        let mut c = crate::Catalog::new();
        let def = crate::FunctionDef {
            name: "f".into(),
            args_repr: "(a varchar, OUT b int)".into(),
            returns: "int".into(),
            language: "sql".into(),
            body: "SELECT 1".into(),
            owner: None,
            acl: None,
            volatility: crate::FN_VOLATILE,
            strict: false,
            security_definer: false,
            leakproof: false,
            parallel: crate::FN_PARALLEL_UNSAFE,
            cost: None,
            rows: None,
            arg_defaults: alloc::vec::Vec::new(),
            config: alloc::vec::Vec::new(),
            older_release: false,
            body_form: None,
        };
        c.create_function(def, false).unwrap();
        let now = crate::function_signature_key("f", "(a varchar, OUT b int)");
        let then = crate::function_signature_key_v110("f", "(a varchar, OUT b int)");
        assert_ne!(now, then);
        let oid = c.oid_of(crate::OidClass::Function, &now).unwrap();
        c.move_oid(crate::OidClass::Function, &now, &then);
        let back = crate::Catalog::deserialize(&c.serialize_at(110)).unwrap();
        assert_eq!(back.oid_of(crate::OidClass::Function, &now), Some(oid));
    }

    #[test]
    fn a_call_passes_what_is_not_out() {
        assert_eq!(
            super::input_args("(a varchar(10), OUT b int)"),
            "(a varchar(10))"
        );
        assert_eq!(super::input_args("(OUT b int)"), "()");
        assert_eq!(
            super::input_args("(INOUT a int, b text)"),
            "(INOUT a int, b text)"
        );
    }
}
