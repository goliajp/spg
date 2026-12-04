//! The one type PostgreSQL 18.6 gives inputs that must share one: the
//! columns of a set operation's branches, the elements of an ARRAY, the
//! results of a CASE, the arguments of COALESCE. The first input's type
//! stands until a later one of its category takes over, one the standing
//! type casts to implicitly and that does not cast back, unless the standing
//! type is its category's preferred one. Inputs of two categories are
//! refused, and so is an input with no implicit cast to the type chosen.

use alloc::string::String;

use spg_storage::DataType;

use super::CASTS;
use crate::system_catalog::builtin_types::category;
use crate::system_catalog::pg_type_oid;

/// Why inputs have no common type.
pub(crate) enum Refusal {
    Unmatched(DataType, DataType),
    NoConversion { from: DataType, to: DataType },
}

impl Refusal {
    /// The refusal in PostgreSQL's words, `construct` naming what was built.
    pub(crate) fn message(&self, construct: &str) -> String {
        let name = crate::conversions::pg_type_name_for_error;
        match self {
            Self::Unmatched(a, b) => {
                alloc::format!(
                    "{construct} types {} and {} cannot be matched",
                    name(*a),
                    name(*b)
                )
            }
            Self::NoConversion { from, to } => alloc::format!(
                "{construct} could not convert type {} to {}",
                name(*from),
                name(*to)
            ),
        }
    }
}

/// An array type's element type.
fn element(oid: i64) -> Option<i64> {
    category(oid)
        .filter(|c| c.0 == b'A' && c.2 != 0)
        .map(|c| c.2)
}

/// Whether a value of `from` becomes a `to` without being asked to; an
/// array does when its elements do.
fn implicit(from: i64, to: i64) -> bool {
    from == to
        || CASTS.iter().any(|c| (c.0, c.1, c.2) == (from, to, "i"))
        || matches!((element(from), element(to)), (Some(a), Some(b)) if implicit(a, b))
}

/// The common type of `types`, in input order; `None` when the category of
/// one of them is not known here.
pub(crate) fn resolve(types: &[DataType]) -> Option<Result<DataType, Refusal>> {
    let mut chosen = *types.first()?;
    let mut at = pg_type_oid(chosen);
    let (mut cat, mut preferred, _) = category(at)?;
    for &t in &types[1..] {
        let oid = pg_type_oid(t);
        if oid == at {
            continue;
        }
        let (its, its_preferred, _) = category(oid)?;
        if its != cat {
            return Some(Err(Refusal::Unmatched(chosen, t)));
        }
        if !preferred && implicit(at, oid) && !implicit(oid, at) {
            (chosen, at, cat, preferred) = (t, oid, its, its_preferred);
        }
    }
    if let Some(&from) = types.iter().find(|t| !implicit(pg_type_oid(**t), at)) {
        return Some(Err(Refusal::NoConversion { from, to: chosen }));
    }
    Some(Ok(chosen))
}

/// The type a column of two branches of `construct` takes, `left`'s and
/// `right`'s; where SPG's own pairing took one, see `types_unify`, the
/// category rule above decides.
pub(crate) fn branches(
    construct: &str,
    left: DataType,
    right: DataType,
) -> Result<DataType, String> {
    match resolve(&[left, right]) {
        Some(Ok(t)) => Ok(t),
        Some(Err(r)) => Err(r.message(construct)),
        None => Err(Refusal::Unmatched(left, right).message(construct)),
    }
}

/// The type a column of two branches of `construct` changes to, `None`
/// where it keeps `left`'s: where SPG pairs the two itself, see
/// `types_unify`, the rule's type when the rule knows them both (a `date`
/// beside a `timestamptz` is a `timestamptz`, a `char` beside a `name` a
/// `name`), else [`branches`].
pub(crate) fn branch_type(
    construct: &str,
    left: DataType,
    right: DataType,
) -> Result<Option<DataType>, String> {
    if !crate::conversions::types_unify(left, right) {
        return branches(construct, left, right).map(Some);
    }
    Ok(match resolve(&[left, right]) {
        Some(Ok(t)) if !same(t, left) => Some(t),
        _ => None,
    })
}

/// Whether `a` and `b` are one type, their modifiers aside.
pub(crate) fn same(a: DataType, b: DataType) -> bool {
    pg_type_oid(a) == pg_type_oid(b)
}

/// The type `prev`, standing, and `next` take in `construct`, and whether
/// the category rule chose it: SPG's own pairing keeps the wider integer,
/// and past that pairing the rule decides, its typed inputs then cast too.
pub(crate) fn pick(
    construct: &str,
    prev: DataType,
    next: DataType,
) -> Result<(DataType, bool), crate::eval::EvalError> {
    if crate::conversions::types_unify(prev, next) {
        let wider = matches!(prev, DataType::Int | DataType::SmallInt);
        return Ok((if wider { next } else { prev }, false));
    }
    let detail = |r: Refusal| crate::eval::EvalError::TypeMismatch {
        detail: r.message(construct),
    };
    match resolve(&[prev, next]) {
        Some(Ok(t)) => Ok((t, true)),
        Some(Err(r)) => Err(detail(r)),
        None => Err(detail(Refusal::Unmatched(prev, next))),
    }
}
