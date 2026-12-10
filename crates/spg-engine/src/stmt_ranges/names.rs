//! The names and oids of a database's range types, by the number their
//! values carry, as the statement gathered them.

use spg_storage::DataType;

#[cfg(feature = "std")]
use super::TYPES;
use super::with_declared;

/// The name of a user range type, its multirange or an array of either.
pub(crate) fn type_name(t: DataType) -> Option<&'static str> {
    let (kind, multi, array) = match t {
        DataType::Range(k) => (k, false, false),
        DataType::Multirange(k) => (k, true, false),
        DataType::ElemArray(spg_storage::ArrayElem::Range(k)) => (k, false, true),
        DataType::ElemArray(spg_storage::ArrayElem::Multirange(k)) => (k, true, true),
        _ => return None,
    };
    with_declared(kind.number()?, |d| {
        d.names[usize::from(multi) + 2 * usize::from(array)]
    })
}

/// The name of the type of a user range or multirange value.
pub(crate) fn value_type_name(v: &spg_storage::Value<'_>) -> Option<&'static str> {
    match v {
        spg_storage::Value::Range { kind, .. } => type_name(DataType::Range(*kind)),
        spg_storage::Value::Multirange { kind, .. } => type_name(DataType::Multirange(*kind)),
        _ => None,
    }
}

/// The key of the type of a user range or multirange value.
pub(crate) fn value_type_key(v: &spg_storage::Value<'_>) -> Option<alloc::string::String> {
    let (kind, multi) = match v {
        spg_storage::Value::Range { kind, .. } => (kind, false),
        spg_storage::Value::Multirange { kind, .. } => (kind, true),
        _ => return None,
    };
    with_declared(kind.number()?, |d| d.keys[usize::from(multi)].clone())
}

/// The oid of a user range or multirange type.
pub(crate) fn type_oid(t: DataType) -> Option<i64> {
    let (kind, multi) = match t {
        DataType::Range(k) => (k, false),
        DataType::Multirange(k) => (k, true),
        _ => return None,
    };
    with_declared(kind.number()?, |d| d.oids[usize::from(multi)])
}

/// Of the user range or multirange type of oid `oid`: whether it is the
/// multirange, its subtype's oid and its range type's oid.
pub(crate) fn user_oid(oid: i64) -> Option<(bool, i64, i64)> {
    #[cfg(feature = "std")]
    return TYPES.with(|t| {
        (t.borrow().iter()).find_map(|d| {
            let multi = match oid {
                o if o == d.oids[0] => false,
                o if o == d.oids[1] => true,
                _ => return None,
            };
            Some((multi, d.oids[2], d.oids[0]))
        })
    });
    #[cfg(not(feature = "std"))]
    {
        let _ = oid;
        None
    }
}

/// The subtype's oid of the range type a call named `name` constructs.
pub(crate) fn constructor_subtype(name: &str) -> Option<i64> {
    let bare = spg_sql::namespace::bare_of(name);
    #[cfg(feature = "std")]
    return TYPES.with(|t| {
        (t.borrow().iter())
            .find(|d| spg_sql::namespace::bare_of(&d.keys[0]).eq_ignore_ascii_case(bare))
            .map(|d| d.oids[2])
    });
    #[cfg(not(feature = "std"))]
    {
        let _ = bare;
        None
    }
}
