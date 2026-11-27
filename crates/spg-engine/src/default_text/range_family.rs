//! The range types an operator or a call is resolved over: the built-in
//! ones and those of the database, each with its subtype and multirange.
//! A polymorphic range parameter binds one range type, so two range types
//! over the same subtype do not meet in `anyrange = anyrange`.

use super::Arg;
use super::resolve::{
    ANYCOMPATIBLEMULTIRANGE, ANYCOMPATIBLERANGE, ANYMULTIRANGE, ANYRANGE, RANGES,
};

/// `r` for a range type, `m` for a multirange type, as `pg_type.typtype`.
pub(super) fn typtype(t: i64) -> Option<u8> {
    crate::system_catalog::builtin_types::typtype(t).or_else(|| {
        crate::stmt_ranges::user_oid(t).map(|(multi, ..)| if multi { b'm' } else { b'r' })
    })
}

/// The subtype of the range type `t`, or of the multirange type `t` when `multi`.
pub(super) fn subtype(t: i64, multi: bool) -> Option<i64> {
    (RANGES.iter())
        .find(|r| if multi { r.2 } else { r.0 } == t)
        .map(|r| r.1)
        .or_else(|| {
            (crate::stmt_ranges::user_oid(t)).and_then(|(m, sub, _)| (m == multi).then_some(sub))
        })
}

/// The range type an argument of type `t` handed to parameter `p` binds.
fn bound_range(p: i64, t: i64) -> Option<i64> {
    let multi = match p {
        ANYRANGE | ANYCOMPATIBLERANGE => false,
        ANYMULTIRANGE | ANYCOMPATIBLEMULTIRANGE => true,
        _ => return None,
    };
    (RANGES.iter())
        .find(|r| if multi { r.2 } else { r.0 } == t)
        .map(|r| r.0)
        .or_else(|| {
            (crate::stmt_ranges::user_oid(t))
                .and_then(|(m, _, range)| (m == multi).then_some(range))
        })
}

/// Whether the range and multirange parameters of `ps` bind one range type.
pub(super) fn agree(ps: &[u32], args: &[Arg]) -> bool {
    let mut bound = (ps.iter().zip(args)).filter_map(|(p, a)| match a {
        Arg::Known(t) => bound_range(i64::from(*p), *t),
        Arg::Unknown => None,
    });
    let first = bound.next();
    bound.all(|r| Some(r) == first)
}
