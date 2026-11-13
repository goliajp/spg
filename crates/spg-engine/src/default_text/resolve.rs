//! Which built-in overload a call reaches, chosen the way PostgreSQL 18.6's
//! documentation lays out function type resolution: the candidates that
//! take the call's argument types by implicit conversion, narrowed to those
//! with the most exact matches, then the most preferred types where a
//! conversion is needed, then by the categories an untyped string can take.

use alloc::vec::Vec;

use crate::system_catalog::builtin_types::category;

/// An argument's type as resolution sees it: a type, or an untyped string
/// or NULL that can become any.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Arg {
    Known(i64),
    Unknown,
}

const ANY: i64 = 2276;
const ANYELEMENT: i64 = 2283;
const ANYARRAY: i64 = 2277;
const ANYNONARRAY: i64 = 2776;
const ANYCOMPATIBLE: i64 = 5077;
const ANYCOMPATIBLEARRAY: i64 = 5078;
const ANYCOMPATIBLENONARRAY: i64 = 5079;

fn is_array(oid: i64) -> bool {
    category(oid).is_some_and(|(c, _, elem)| c == b'A' && elem != 0)
}

/// Whether a parameter is polymorphic, taking its type from the call.
pub(crate) fn polymorphic(p: i64) -> bool {
    category(p).is_some_and(|(c, ..)| c == b'P') && !matches!(p, 2275 | 2281 | 705)
}

/// Whether an argument of type `a` reaches parameter `p` without an
/// explicit cast.
fn reaches(a: Arg, p: i64) -> bool {
    // nothing a call hands over is of type internal, not even an untyped string
    if p == 2281 {
        return false;
    }
    let Arg::Known(a) = a else { return true };
    match p {
        _ if a == p => true,
        ANY | ANYELEMENT | ANYCOMPATIBLE => true,
        ANYARRAY | ANYCOMPATIBLEARRAY => is_array(a),
        ANYNONARRAY | ANYCOMPATIBLENONARRAY => !is_array(a),
        _ => crate::casts::CASTS
            .iter()
            .any(|&(s, t, ctx, _)| s == a && t == p && ctx == "i"),
    }
}

fn cat_of(p: i64) -> Option<(u8, bool)> {
    category(p).map(|(c, pref, _)| (c, pref))
}

/// Keeps the candidates scoring highest, all of them when none scores.
fn keep_best(cands: &mut Vec<&[u32]>, score: impl Fn(&[u32]) -> usize) {
    let best = cands.iter().map(|c| score(c)).max().unwrap_or(0);
    cands.retain(|c| score(c) == best);
}

/// The parameter types and the return type of the overload of `name` that
/// a call with `args` reaches, or `None` where no single one does.
pub(crate) fn resolve(name: &str, args: &[Arg]) -> Option<(&'static [u32], i64)> {
    let n = i32::try_from(args.len()).ok()?;
    let rows: Vec<(&'static [u32], i64)> = super::calls::procs_named(name)
        .filter(|(.., nargs, _)| *nargs == n)
        .filter_map(|(oid, .., ret)| {
            Some((
                crate::system_catalog::proc_argtypes::proc_argtypes(*oid)?,
                *ret,
            ))
        })
        .collect();
    let ps = choose(&rows.iter().map(|r| r.0).collect::<Vec<_>>(), args)?;
    rows.into_iter().find(|r| r.0 == ps)
}

fn choose<'a>(rows: &[&'a [u32]], args: &[Arg]) -> Option<&'a [u32]> {
    let mut cands: Vec<&'a [u32]> = (rows.iter().copied())
        .filter(|ps| ps.len() == args.len())
        .filter(|ps| (args.iter().zip(ps.iter())).all(|(a, p)| reaches(*a, i64::from(*p))))
        .collect();
    cands.sort_unstable();
    cands.dedup();
    if cands.len() > 1 {
        keep_best(&mut cands, |ps| {
            (args.iter().zip(ps))
                .filter(|(a, p)| **a == Arg::Known(i64::from(**p)))
                .count()
        });
    }
    if cands.len() > 1 {
        // a preferred type of the argument's own category, where it converts
        keep_best(&mut cands, |ps| {
            (args.iter().zip(ps))
                .filter(|(a, p)| match a {
                    Arg::Known(a) if *a != i64::from(**p) => {
                        let (pc, pp) = cat_of(i64::from(**p)).unwrap_or((0, false));
                        pp && cat_of(*a).is_some_and(|(ac, _)| ac == pc)
                    }
                    _ => false,
                })
                .count()
        });
    }
    for (i, _) in args.iter().enumerate().filter(|(_, a)| **a == Arg::Unknown) {
        if cands.len() < 2 {
            break;
        }
        let cats: Vec<(u8, bool)> = cands
            .iter()
            .map(|ps| cat_of(i64::from(ps[i])).unwrap_or((0, false)))
            .collect();
        let chosen = if cats.iter().any(|(c, _)| *c == b'S') {
            b'S'
        } else if cats.iter().all(|(c, _)| *c == cats[0].0) {
            cats[0].0
        } else {
            return None;
        };
        let any_preferred = cats.iter().any(|&(c, p)| c == chosen && p);
        let mut at = 0;
        cands.retain(|_| {
            let (c, p) = cats[at];
            at += 1;
            c == chosen && (p || !any_preferred)
        });
    }
    if cands.len() > 1 {
        // the untyped arguments taken as the one type all the others share
        let mut known = args.iter().filter_map(|a| match a {
            Arg::Known(t) => Some(*t),
            Arg::Unknown => None,
        });
        if let Some(t) = known.next()
            && known.all(|k| k == t)
            && args.contains(&Arg::Unknown)
        {
            let fit: Vec<_> = cands
                .iter()
                .filter(|ps| {
                    (args.iter().zip(ps.iter()))
                        .filter(|(a, _)| **a == Arg::Unknown)
                        .all(|(_, p)| reaches(Arg::Known(t), i64::from(*p)))
                })
                .copied()
                .collect();
            if fit.len() == 1 {
                return Some(fit[0]);
            }
        }
    }
    match cands.as_slice() {
        [one] => Some(one),
        _ => None,
    }
}

/// The operand types of the binary operator `name` that `l` and `r` reach;
/// an untyped side is tried first as the other side's type.
pub(crate) fn resolve_operator(name: &str, l: Arg, r: Arg) -> Option<[u32; 2]> {
    let pairs: Vec<[u32; 2]> = crate::system_catalog::builtin_operators()
        .filter(|&(_, n, lt, rt)| n == name && lt != 0 && rt != 0)
        .filter_map(|(.., lt, rt)| Some([u32::try_from(lt).ok()?, u32::try_from(rt).ok()?]))
        .collect();
    if let (Arg::Known(t), Arg::Unknown) | (Arg::Unknown, Arg::Known(t)) = (l, r)
        && let Ok(t) = u32::try_from(t)
        && pairs.contains(&[t, t])
    {
        return Some([t, t]);
    }
    let rows: Vec<&[u32]> = pairs.iter().map(|p| &p[..]).collect();
    choose(&rows, &[l, r]).map(|p| [p[0], p[1]])
}

/// The type an untyped operand beside one of type `t` takes under the
/// binary operator `op`, on the left or the right.
pub(crate) fn untyped_operand(op: &str, t: i64, left: bool) -> Option<i64> {
    let (l, r) = if left {
        (Arg::Unknown, Arg::Known(t))
    } else {
        (Arg::Known(t), Arg::Unknown)
    };
    let p = i64::from(resolve_operator(op, l, r)?[usize::from(!left)]);
    (!polymorphic(p)).then_some(p)
}

#[cfg(test)]
mod tests {
    use super::{Arg, choose};
    use Arg::{Known, Unknown};

    #[test]
    fn an_untyped_string_reaches_no_internal_parameter() {
        assert_eq!(choose(&[&[2281]], &[Unknown]), None);
        assert_eq!(choose(&[&[2275]], &[Unknown]), Some(&[2275][..]));
    }

    #[test]
    fn a_polymorphic_parameter_takes_what_fits_it() {
        assert_eq!(
            choose(&[&[2283, 23]], &[Known(25), Known(21)]),
            Some(&[2283, 23][..])
        );
        assert_eq!(choose(&[&[2276]], &[Known(1082)]), Some(&[2276][..]));
        assert_eq!(choose(&[&[5077]], &[Known(1082)]), Some(&[5077][..]));
        assert_eq!(choose(&[&[2277]], &[Known(1007)]), Some(&[2277][..]));
        assert_eq!(choose(&[&[2277]], &[Known(23)]), None);
        assert_eq!(choose(&[&[2776]], &[Known(23)]), Some(&[2776][..]));
        assert_eq!(choose(&[&[2776]], &[Known(1007)]), None);
    }

    #[test]
    fn only_an_implicit_conversion_reaches_a_parameter() {
        // int4 -> int2 is an assignment cast
        assert_eq!(choose(&[&[21]], &[Known(23)]), None);
        assert_eq!(choose(&[&[23]], &[Known(21)]), Some(&[23][..]));
    }

    #[test]
    fn exact_matches_then_preferred_types_narrow_the_candidates() {
        assert_eq!(
            choose(&[&[701], &[1700], &[23]], &[Known(23)]),
            Some(&[23][..])
        );
        // float8 is the numbers' preferred type
        assert_eq!(choose(&[&[701], &[1700]], &[Known(23)]), Some(&[701][..]));
    }

    #[test]
    fn an_untyped_string_takes_the_string_category_first() {
        assert_eq!(
            choose(&[&[25, 23], &[17, 23], &[1560, 23]], &[Unknown, Known(21)]),
            Some(&[25, 23][..])
        );
        // no string candidate and two categories: no choice
        assert_eq!(choose(&[&[23], &[1082]], &[Unknown]), None);
        // one category, not a string's
        assert_eq!(choose(&[&[23, 21], &[20, 21]], &[Unknown, Known(21)]), None);
        assert_eq!(choose(&[&[23], &[701]], &[Unknown]), Some(&[701][..]));
    }

    #[test]
    fn an_untyped_string_takes_its_categorys_preferred_type() {
        assert_eq!(choose(&[&[25], &[1042]], &[Unknown]), Some(&[25][..]));
        assert_eq!(choose(&[&[19], &[1042]], &[Unknown]), None);
    }

    #[test]
    fn untyped_strings_take_the_type_every_typed_argument_shares() {
        // int8 -> int2 is not implicit, so only one candidate takes int8 twice
        assert_eq!(
            choose(&[&[20, 20], &[20, 21]], &[Known(20), Unknown]),
            Some(&[20, 20][..])
        );
    }

    #[test]
    fn an_untyped_operand_meets_only_binary_operators() {
        // `~` is a prefix operator on integers and a binary one on strings
        assert_eq!(super::resolve_operator("~", Unknown, Known(23)), None);
        assert_eq!(
            super::resolve_operator("-", Known(1082), Unknown),
            Some([1082, 1082])
        );
    }

    #[test]
    fn one_signature_listed_twice_is_one_candidate() {
        assert_eq!(choose(&[&[25], &[25]], &[Known(25)]), Some(&[25][..]));
    }
}
