//! Which function a call of a name some user function has reaches, chosen
//! the way PostgreSQL 18.6 resolves a function call: every candidate the
//! name reaches on the search path (the user functions, their defaults and
//! VARIADIC spread to the call's argument count, the built-ins of the name,
//! and `information_schema`'s helper where the path lists that schema), an
//! exact match first, else those the arguments reach by
//! implicit conversion, narrowed as [`super::resolve`] narrows them.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, FunctionDef, OidClass};

use super::resolve::{bindings_agree, narrow, reaches};
use super::{Arg, Unresolved};
use crate::eval::functions::info_schema_helpers;

/// The function a call reaches.
pub(crate) enum Reached<'c> {
    /// a user function, and the parameter type each argument converts to
    User(&'c FunctionDef, Vec<i64>),
    Builtin,
    /// the `information_schema` helper of the name
    Helper,
}

#[derive(Clone, Copy)]
enum Which<'c> {
    User(&'c FunctionDef),
    Builtin,
    Helper,
}

struct Candidate<'c> {
    which: Which<'c>,
    params: Vec<u32>,
    /// the parameters a domain is reached through: its base type
    reach: Vec<u32>,
    /// the search path's order, the built-ins' place in it included
    at: (u8, usize),
    spread: bool,
    /// another candidate of the same schema takes the same types
    twin: bool,
}

const FIRST_USER_OID: i64 = 16384;

/// A user type's oid and the base type a domain reaches; a built-in's twice.
fn type_oids(cat: &Catalog, name: &str) -> Option<(u32, u32)> {
    if let Some(o) = crate::conversions::regtype_name_to_oid(name) {
        let o = u32::try_from(o).ok()?;
        return Some((o, o));
    }
    let (key, array) = crate::user_type_arrays::resolve_stored_type(cat, name)?;
    let (oid, _) = crate::user_type_arrays::type_identity(cat, &key, array)?;
    let base = match cat.domain_types().get(&key) {
        Some(d) if !array => crate::system_catalog::pg_type_oid(d.base_type),
        _ => oid,
    };
    Some((u32::try_from(oid).ok()?, u32::try_from(base).ok()?))
}

/// The element type a VARIADIC parameter of type `name` spreads to.
fn spread_type(name: &str) -> Option<&str> {
    match name {
        "anyarray" => Some("anyelement"),
        "anycompatiblearray" => Some("anycompatible"),
        _ => name.strip_suffix("[]"),
    }
}

/// Parameter types, and the element type a VARIADIC one spreads to.
type Params = (Vec<(u32, u32)>, Option<(u32, u32)>);

/// The [`Params`] of input types `names`; `None` when one is not a type
/// this names.
fn param_types(cat: &Catalog, names: &[String], variadic: bool) -> Option<Params> {
    let types = (names.iter())
        .map(|t| type_oids(cat, t))
        .collect::<Option<Vec<_>>>()?;
    if !variadic {
        return Some((types, None));
    }
    let elem = type_oids(cat, spread_type(names.last()?)?)?;
    Some((types, Some(elem)))
}

/// Whether a call of arguments `given` reaches input types `names`, the
/// last `defaults` of them with a default.
pub(crate) fn takes(
    cat: &Catalog,
    names: &[String],
    variadic: bool,
    defaults: usize,
    given: &[Arg],
) -> bool {
    let Some((mut types, spread)) = param_types(cat, names, variadic) else {
        return false;
    };
    // fewer arguments than parameters: defaults fill the rest, the VARIADIC one's too
    let spread = spread.filter(|_| given.len() >= types.len());
    let least = match spread {
        Some(elem) => {
            let fixed = types.len();
            types.pop();
            types.resize(given.len(), elem);
            fixed
        }
        None => types.len() - defaults,
    };
    let reach: Vec<u32> = types.into_iter().map(|(_, base)| base).collect();
    (least..=reach.len()).contains(&given.len())
        && (given.iter().zip(&reach)).all(|(a, p)| converts(*a, i64::from(*p)))
        && bindings_agree(&reach[..given.len()], given)
}

/// `f` as a candidate for a call of `given` arguments, if it takes one.
fn user_candidate(
    f: &FunctionDef,
    (mut types, spread): Params,
    given: usize,
    gathered: bool,
    at: (u8, usize),
) -> Option<Candidate<'_>> {
    if gathered {
        if spread.is_none() || given != types.len() {
            return None;
        }
    } else if let Some(elem) = spread {
        if given < types.len() {
            return None;
        }
        types.pop();
        types.resize(given, elem);
    } else if !(types.len().saturating_sub(f.arg_defaults.len())..=types.len()).contains(&given) {
        return None;
    }
    types.truncate(given);
    let (params, reach) = types.into_iter().unzip();
    Some(Candidate {
        which: Which::User(f),
        params,
        reach,
        at,
        spread: spread.is_some() && !gathered,
        twin: false,
    })
}

/// A candidate of SPG's own, taking exactly `params`.
fn own<'c>(which: Which<'c>, params: &[u32], at: (u8, usize)) -> Candidate<'c> {
    Candidate {
        which,
        params: params.to_vec(),
        reach: params.to_vec(),
        at,
        spread: false,
        twin: false,
    }
}

/// Every candidate a call of `name` with `given` arguments has: a later one
/// taking the same types as an earlier one is hidden by it, and two of the
/// same schema leave the call ambiguous, but for a VARIADIC one, which the
/// other hides. `None` when no user function has the name, or one of its
/// types is not one this names.
fn candidates<'c>(
    cat: &'c Catalog,
    name: &str,
    given: usize,
    gathered: bool,
) -> Option<Vec<Candidate<'c>>> {
    let helper = info_schema_helpers::param_oids(name);
    let users = match helper {
        Some(_) => info_schema_helpers::rivals(cat, name),
        None => cat.functions_on_path(name),
    };
    if users.is_empty() {
        return None;
    }
    // the built-ins come first, unless the path lists pg_catalog after a schema
    let path = cat.effective_search_path();
    let ahead_of_catalog = cat.schemas_before_catalog();
    let place = |schema: &str| {
        let named = |s: &String| s.eq_ignore_ascii_case(schema);
        let ahead = ahead_of_catalog.iter().any(named);
        (
            if ahead { 0 } else { 2 },
            path.iter().position(named).unwrap_or(0),
        )
    };
    let mut found = Vec::new();
    for f in users {
        let at = place(f.schema());
        let names = spg_storage::signature::identity_types(&f.args_repr);
        let params = param_types(cat, &names, crate::routine_defaults::variadic(f))?;
        found.extend(user_candidate(f, params, given, gathered, at));
    }
    if let Some(ps) = helper {
        // pg_proc lists it, but it is in information_schema
        if !gathered && ps.len() == given && cat.schema_on_path("information_schema") {
            found.push(own(Which::Helper, &ps, place("information_schema")));
        }
    } else if !spg_sql::namespace::is_qualified(name) {
        let lower = name.to_ascii_lowercase();
        let builtins = super::builtin_procs::taking(&lower, given, gathered)
            .filter(|b| !cat.builtin_hidden(OidClass::Function, u32::try_from(b.oid).unwrap_or(0)));
        found.extend(builtins.map(|b| Candidate {
            spread: b.spread,
            ..own(Which::Builtin, &b.params, (1, 0))
        }));
    }
    found.sort_by_key(|c| c.at);
    let mut kept: Vec<Candidate<'c>> = Vec::with_capacity(found.len());
    for c in found {
        match kept.iter_mut().find(|k| k.params == c.params) {
            None => kept.push(c),
            Some(k) if k.at == c.at && k.spread && !c.spread => *k = c,
            // two built-ins spread to the same types are PostgreSQL's own choice
            Some(k)
                if k.at == c.at && k.spread == c.spread && !matches!(c.which, Which::Builtin) =>
            {
                k.twin = true;
            }
            Some(_) => {}
        }
    }
    Some(kept)
}

/// Whether an argument of type `a` converts to parameter `p`, an array
/// where its elements do.
fn converts(a: Arg, p: i64) -> bool {
    let element = |t: i64| match crate::system_catalog::builtin_types::category(t) {
        // the vectors are no arrays of their elements
        Some((b'A', _, e)) if e != 0 && !matches!(t, 22 | 30) => Some(e),
        _ => None,
    };
    reaches(a, p)
        || matches!(a, Arg::Known(t) if matches!((element(t), element(p)),
            (Some(from), Some(to)) if reaches(Arg::Known(from), to)))
}

/// The base type of a domain argument, which resolution reads it as.
fn base_arg(cat: &Catalog, a: Arg) -> Arg {
    let Arg::Known(t) = a else { return a };
    if t < FIRST_USER_OID {
        return a;
    }
    let key = u32::try_from(t)
        .ok()
        .and_then(|o| cat.object_for_oid(OidClass::Type, o));
    match key.and_then(|k| cat.domain_types().get(k)) {
        Some(d) => Arg::Known(crate::system_catalog::pg_type_oid(d.base_type)),
        None => a,
    }
}

/// The function a call of `name` with arguments of types `args` reaches,
/// or why none does; `gathered` where the last one is written VARIADIC,
/// the parameter's array as it is. `None` when no user function has the name, so the
/// call is the built-ins' alone, or a user function's type is one this
/// does not name.
pub(crate) fn reach_call<'c>(
    cat: &'c Catalog,
    name: &str,
    args: &[Arg],
    gathered: bool,
) -> Option<Result<Reached<'c>, Unresolved>> {
    let cands = candidates(cat, name, args.len(), gathered)?;
    let picked = |c: &Candidate<'c>| match (c.twin, c.which) {
        (true, _) => Err(Unresolved::Ambiguous),
        (false, Which::User(f)) => Ok(Reached::User(
            f,
            c.params.iter().map(|p| i64::from(*p)).collect(),
        )),
        (false, Which::Builtin) => Ok(Reached::Builtin),
        (false, Which::Helper) => Ok(Reached::Helper),
    };
    let exact = |c: &&Candidate<'_>| {
        (args.iter().zip(&c.params)).all(|(a, p)| *a == Arg::Known(i64::from(*p)))
    };
    if let Some(c) = cands.iter().find(exact) {
        return Some(picked(c));
    }
    let based: Vec<Arg> = args.iter().map(|a| base_arg(cat, *a)).collect();
    let taking: Vec<&Candidate<'c>> = (cands.iter())
        .filter(|c| (based.iter().zip(&c.reach)).all(|(a, p)| converts(*a, i64::from(*p))))
        .filter(|c| bindings_agree(&c.reach, &based))
        .collect();
    if taking.is_empty() {
        return Some(Err(Unresolved::Missing));
    }
    let chosen = narrow(taking.iter().map(|c| &c.params[..]).collect(), &based);
    let mut matching = taking.into_iter().filter(|c| Some(&c.params[..]) == chosen);
    Some(match (matching.next(), matching.next()) {
        (Some(c), None) => picked(c),
        _ => Err(Unresolved::Ambiguous),
    })
}

/// The name an argument's type is shown by in a refusal.
pub(crate) fn shown_type(cat: &Catalog, a: Arg) -> String {
    let Arg::Known(t) = a else {
        return String::from("unknown");
    };
    if let Some(n) = crate::conversions::regtype_oid_to_name_owned(t) {
        return n;
    }
    let key = u32::try_from(t)
        .ok()
        .and_then(|o| cat.object_for_oid(OidClass::Type, o));
    key.map_or_else(
        || String::from("unknown"),
        |k| spg_sql::namespace::bare_of(&spg_sql::namespace::display_key(k)).into(),
    )
}

/// PostgreSQL's refusal of a call of `name` that reaches no function, or
/// more than one.
pub(crate) fn refusal(
    cat: &Catalog,
    name: &str,
    args: &[Arg],
    why: Unresolved,
) -> crate::eval::EvalError {
    let types: Vec<String> = args.iter().map(|a| shown_type(cat, *a)).collect();
    let call = alloc::format!(
        "{}({})",
        spg_sql::namespace::display_key(name),
        types.join(", ")
    );
    let detail = match why {
        Unresolved::Missing => {
            alloc::format!(
                "function {call} does not exist{}",
                crate::eval::NO_FUNCTION_HINT
            )
        }
        Unresolved::Ambiguous => alloc::format!(
            "function {call} is not unique\nHINT:  Could not choose a best candidate function. \
             You might need to add explicit type casts."
        ),
    };
    crate::eval::EvalError::TypeMismatch { detail }
}
