//! The built-in functions a call of a name can reach, as PostgreSQL 18.6's
//! `pg_proc` lists them, set-returning ones included: their argument types
//! with a VARIADIC last one spread over the call's trailing arguments, and
//! without those a call may leave out to their defaults.

use alloc::vec::Vec;

use crate::system_catalog::{function_oids, proc_argmeta, proc_argtypes, srf_procs};

struct Builtin {
    oid: i64,
    /// a function or a window function, not an aggregate or set-returning
    plain: bool,
    name: &'static str,
    types: &'static [u32],
    /// the element type of a VARIADIC last parameter, else 0
    spread: u32,
    defaults: usize,
}

/// The types a built-in takes a call's arguments as, and whether its last
/// parameter gathers them.
pub(super) struct Taking {
    pub(super) oid: i64,
    pub(super) params: Vec<u32>,
    pub(super) spread: bool,
}

fn by_name() -> &'static [Builtin] {
    static ALL: spin::Once<Vec<Builtin>> = spin::Once::new();
    ALL.call_once(|| {
        let listed = function_oids::listed_procs().filter_map(|(oid, name, kind, nargs, _)| {
            let none: &'static [u32] = &[];
            let types = proc_argtypes::proc_argtypes(*oid).or((*nargs == 0).then_some(none))?;
            Some((*oid, *name, matches!(*kind, "f" | "w"), types))
        });
        let sets = srf_procs::SRFS
            .iter()
            .map(|s| (s.oid, s.name, false, s.args));
        let mut all: Vec<Builtin> = listed
            .chain(sets)
            .map(|(oid, name, plain, types)| {
                let meta = proc_argmeta::of(oid);
                Builtin {
                    oid,
                    plain,
                    name,
                    types,
                    spread: meta.map_or(0, |m| u32::try_from(m.1).unwrap_or(0)),
                    defaults: meta.map_or(0, |m| usize::try_from(m.2).unwrap_or(0)),
                }
            })
            .collect();
        all.sort_by_key(|b| (b.name, b.oid));
        all.dedup_by_key(|b| b.oid);
        all
    })
}

fn named(name: &str) -> impl Iterator<Item = &'static Builtin> + use<'_> {
    let all = by_name();
    let start = all.partition_point(|b| b.name < name);
    all[start..].iter().take_while(move |b| b.name == name)
}

/// Whether `name` (lower case) is a built-in function's, a window function's
/// too.
pub(crate) fn is_name(name: &str) -> bool {
    named(name).any(|b| b.plain)
}

/// The built-ins named `name` (lower case) that take a call of `given`
/// arguments; with `gathered`, whose last one is a VARIADIC parameter's
/// array already, only those with such a parameter.
pub(super) fn taking(
    name: &str,
    given: usize,
    gathered: bool,
) -> impl Iterator<Item = Taking> + use<'_> {
    named(name).filter_map(move |b| {
        let mut params = b.types.to_vec();
        let spread = b.spread != 0 && !gathered;
        if gathered {
            if b.spread == 0 || given != params.len() {
                return None;
            }
        } else if spread && given >= params.len() {
            params.pop();
            params.resize(given, b.spread);
        } else if (params.len().saturating_sub(b.defaults)..=params.len()).contains(&given) {
            params.truncate(given);
        } else {
            return None;
        }
        Some(Taking {
            oid: b.oid,
            params,
            spread,
        })
    })
}

/// Whether one of the `reachable` built-ins named `name` (lower case) takes
/// a call of `given` arguments.
pub(crate) fn takes(name: &str, given: usize, reachable: impl Fn(i64) -> bool) -> bool {
    taking(name, given, false).any(|t| reachable(t.oid))
}

/// Whether every built-in named `name` (lower case) that takes a call of
/// `given` arguments takes its argument `at` as a `regclass`.
pub(crate) fn takes_regclass(name: &str, given: usize, at: usize) -> bool {
    const REGCLASS: u32 = 2205;
    let mut all = taking(name, given, false).peekable();
    all.peek().is_some() && all.all(|t| t.params.get(at) == Some(&REGCLASS))
}
