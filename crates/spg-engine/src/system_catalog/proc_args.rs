//! A user function's parameters as `pg_proc` lists them, read from its
//! stored argument list (`(a integer, OUT o integer, text)`).

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, Value};

/// One parameter: its `proargmodes` letter (`i`, `o`, `b`), its name if
/// it has one, and its type as written.
struct Param {
    mode: char,
    name: Option<String>,
    ty: String,
}

fn params(args_repr: &str) -> Vec<Param> {
    let inner = args_repr.trim();
    let inner = inner
        .strip_prefix('(')
        .and_then(|i| i.strip_suffix(')'))
        .unwrap_or(inner);
    if inner.trim().is_empty() {
        return Vec::new();
    }
    inner
        .split(',')
        .map(|part| {
            let part = part.trim();
            let (mode, rest) = match part.split_once(char::is_whitespace) {
                Some((m, rest)) if m.eq_ignore_ascii_case("out") => ('o', rest.trim()),
                Some((m, rest)) if m.eq_ignore_ascii_case("inout") => ('b', rest.trim()),
                Some((m, rest)) if m.eq_ignore_ascii_case("variadic") => ('v', rest.trim()),
                _ => ('i', part),
            };
            // a nameless parameter of a type of two words (`double
            // precision`) has no name to split off
            let typed = crate::conversions::type_name_to_data_type(rest).is_some();
            match rest.split_once(char::is_whitespace).filter(|_| !typed) {
                Some((name, ty)) => Param {
                    mode,
                    name: Some(name.into()),
                    ty: ty.trim().into(),
                },
                None => Param {
                    mode,
                    name: None,
                    ty: rest.into(),
                },
            }
        })
        .collect()
}

fn listed(ps: &[&Param]) -> String {
    let each: Vec<String> = ps
        .iter()
        .map(|p| match &p.name {
            Some(n) => alloc::format!("{n} {}", p.ty),
            None => p.ty.clone(),
        })
        .collect();
    alloc::format!("({})", each.join(", "))
}

/// The argument list a call passes, OUT parameters left out.
pub(super) fn input_repr(args_repr: &str) -> String {
    let ps = params(args_repr);
    listed(&ps.iter().filter(|p| p.mode != 'o').collect::<Vec<_>>())
}

/// `pg_get_function_arguments`: each parameter as PG prints it, with its
/// mode when not IN.
pub(super) fn argument_list(cat: &Catalog, args_repr: &str) -> String {
    let each: Vec<String> = params(args_repr)
        .iter()
        .map(|p| {
            let mode = match p.mode {
                'o' => "OUT ",
                'b' => "INOUT ",
                'v' => "VARIADIC ",
                _ => "",
            };
            let ty = super::shown_type_word(cat, &p.ty);
            match &p.name {
                Some(n) => alloc::format!("{mode}{} {ty}", spg_sql::keywords::quote(n)),
                None => alloc::format!("{mode}{ty}"),
            }
        })
        .collect();
    each.join(", ")
}

/// `proallargtypes` and `proargmodes`: NULL when every parameter is IN.
pub(super) fn all_types_and_modes(
    cat: &Catalog,
    args_repr: &str,
) -> (Value<'static>, Value<'static>) {
    let ps = params(args_repr);
    if ps.iter().all(|p| p.mode == 'i') {
        return (Value::Null, Value::Null);
    }
    let all = super::function_oids::declared_arg_oids(cat, &listed(&ps.iter().collect::<Vec<_>>()));
    let all = all.into_iter().map(|o| Some(i64::from(o))).collect();
    let modes: Vec<String> = ps.iter().map(|p| String::from(p.mode)).collect();
    let modes = Value::text(alloc::format!("{{{}}}", modes.join(",")));
    (Value::BigIntArray(all), modes)
}

/// The oid of every parameter's type, whatever its mode.
pub(super) fn every_type_oid(cat: &Catalog, args_repr: &str) -> Vec<u32> {
    let ps = params(args_repr);
    super::function_oids::declared_arg_oids(cat, &listed(&ps.iter().collect::<Vec<_>>()))
}

/// `proargnames`: each parameter's name, `""` for one without; NULL when
/// none has a name.
pub(super) fn names(args_repr: &str) -> Value<'static> {
    let ps = params(args_repr);
    if ps.iter().all(|p| p.name.is_none()) {
        return Value::Null;
    }
    Value::TextArray(
        ps.into_iter()
            .map(|p| Some(p.name.unwrap_or_default()))
            .collect(),
    )
}

/// `provariadic`: the element type of a VARIADIC last parameter, else 0.
pub(super) fn variadic_oid(cat: &Catalog, args_repr: &str) -> i64 {
    let Some(p) = params(args_repr).into_iter().find(|p| p.mode == 'v') else {
        return 0;
    };
    let element = p.ty.trim_end().strip_suffix("[]").unwrap_or(&p.ty);
    let oids = super::function_oids::declared_arg_oids(cat, &alloc::format!("({element})"));
    oids.first().map_or(0, |o| i64::from(*o))
}

/// A user function's argument list as PG prints it
/// (`pg_get_function_arguments`).
pub(crate) fn function_argument_list(
    cat: &Catalog,
    f: &spg_storage::FunctionDef,
) -> alloc::string::String {
    argument_list(cat, &f.args_repr)
}

/// A user function's result type as PG prints it
/// (`pg_get_function_result`).
pub(crate) fn function_result_type(
    cat: &Catalog,
    f: &spg_storage::FunctionDef,
) -> alloc::string::String {
    let r = f.returns.trim();
    match r.strip_prefix("SETOF ") {
        Some(t) => alloc::format!("SETOF {}", shown_type_word(cat, t.trim())),
        None => shown_type_word(cat, r),
    }
}

/// A declared type as PostgreSQL prints it: a type made here by the name
/// the search path finds it under, else with its schema.
pub(crate) fn shown_type_word(cat: &Catalog, word: &str) -> alloc::string::String {
    match crate::user_type_arrays::resolve_stored_type(cat, word.trim()) {
        Some((key, array)) => alloc::format!(
            "{}{}",
            crate::user_type_arrays::typeof_shown(cat, &key),
            if array { "[]" } else { "" }
        ),
        // an extension's type, qualified when the path does not reach its schema
        None => {
            let w = word.trim();
            // a table's row type, `public.t` where a temporary `t` hides it
            if let Some(rel) = stored_relation(cat, w) {
                return crate::user_type_arrays::typeof_shown(cat, &rel);
            }
            let (base, array) = w.strip_suffix("[]").map_or((w, ""), |b| (b, "[]"));
            match super::extension_types::shown_for_written(cat, base) {
                Some(shown) => alloc::format!("{shown}{array}"),
                None => super::canonical_type_word(word),
            }
        }
    }
}

/// A built-in's `proallargtypes`, `proargmodes`, `proargnames` and
/// `proargdefaults`, in the forms a user function's take above.
pub(super) fn builtin_meta(meta: Option<&super::proc_argmeta::ArgMeta>) -> [Value<'static>; 4] {
    let Some(&(_, _, _, all, modes, names, defaults)) = meta else {
        return [Value::Null, Value::Null, Value::Null, Value::Null];
    };
    [
        all.map_or(Value::Null, |a| {
            Value::BigIntArray(a.iter().map(|&o| Some(o)).collect())
        }),
        modes.map_or(Value::Null, |m| {
            let each: Vec<String> = m.chars().map(String::from).collect();
            Value::text(alloc::format!("{{{}}}", each.join(",")))
        }),
        names.map_or(Value::Null, |n| {
            Value::TextArray(n.iter().map(|s| Some(String::from(*s))).collect())
        }),
        defaults.map_or(Value::Null, |d| Value::text(String::from(d))),
    ]
}

/// The relation whose row type a signature keeps as `word`: by its key, a
/// bare name being public's.
pub(crate) fn stored_relation(cat: &Catalog, word: &str) -> Option<alloc::string::String> {
    use super::row_types::{row_type_key, type_row_key};
    let public = (!word.contains('.'))
        .then(|| row_type_key(cat, &alloc::format!("public.{word}")))
        .flatten();
    public.or_else(|| type_row_key(cat, word))
}
