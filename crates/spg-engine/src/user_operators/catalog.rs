//! What the catalog says of the user operators: their `pg_operator`
//! rows and the names `regoper` / `regoperator` read and write.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{OperatorKey, Row, Value};

use super::{builtin, signature, symbol};
use crate::user_casts::type_key;

/// `pg_operator`'s rows for the user operators.
pub(crate) fn pg_operator_rows(
    cat: &spg_storage::Catalog,
    roles: &crate::role_directory::RoleDirectory,
) -> Vec<Row<'static>> {
    let oid_of = |class, key: &str| cat.oid_of(class, key).map_or(0, i64::from);
    let op_oid = |k: &OperatorKey| {
        oid_of(
            spg_storage::OidClass::Operator,
            &spg_storage::operator_oid_key(k),
        )
    };
    let type_oid = |k: &str| match k {
        "" => 0,
        _ => cat
            .oid_of(spg_storage::OidClass::Type, k)
            .map(i64::from)
            .or_else(|| crate::conversions::regtype_name_to_oid(k))
            .unwrap_or(0),
    };
    // the operator `written` names over the same types, either way round
    let named = |written: &Option<String>, left: &str, right: &str| {
        let w = spg_sql::namespace::written_key(written.as_deref()?);
        cat.operators_named(&w)
            .into_iter()
            .find(|((_, l, r), _)| (l == right && r == left) || (l == left && r == right))
            .map(|(k, _)| op_oid(k))
    };
    cat.user_operators()
        .map(|(key, def)| {
            let (name, left, right) = key;
            let (code_oid, code, result) = if def.function == builtin::INT4PL_KEY {
                (
                    builtin::INT4PL_OID,
                    String::from(builtin::INT4PL_NAME),
                    crate::system_catalog::pg_type_oid(builtin::INT4PL_RESULT),
                )
            } else if let Some(f) = cat.function_by_key(&def.function) {
                (
                    oid_of(spg_storage::OidClass::Function, &def.function),
                    spg_sql::namespace::display_key(&f.name),
                    crate::system_catalog::declared_return_oid(cat, &f.returns),
                )
            } else {
                (0, String::from("-"), 0)
            };
            Row::new(alloc::vec![
                Value::BigInt(op_oid(key)),
                Value::text(String::from(symbol(name))),
                Value::BigInt(crate::system_catalog::namespace_oid_for_relname(cat, name)),
                Value::BigInt(roles.owner_oid(Some(&def.owner))),
                Value::Char1(if left.is_empty() { b'l' } else { b'b' }),
                Value::Bool(def.merges),
                Value::Bool(def.hashes),
                Value::BigInt(type_oid(left)),
                Value::BigInt(type_oid(right)),
                Value::BigInt(result),
                Value::BigInt(named(&def.commutator, left, right).unwrap_or(0)),
                Value::BigInt(named(&def.negator, left, right).unwrap_or(0)),
                Value::RegProc(code_oid, code.into()),
                estimator(def.restrict.as_deref(), false),
                estimator(def.join.as_deref(), true),
            ])
        })
        .collect()
}

/// An estimator's `oprrest` / `oprjoin`, `-` for none.
fn estimator(name: Option<&str>, join: bool) -> Value<'static> {
    match name.and_then(|n| crate::system_catalog::selectivity_procs::estimator(n, join)) {
        Some((oid, name)) => Value::RegProc(oid, name.into()),
        None => Value::RegProc(0, "-".into()),
    }
}

/// The user operator `'name(left,right)'::regoperator` names (`left` is
/// `NONE` for a prefix operator).
pub(crate) fn regoperator_oid(
    cat: &spg_storage::Catalog,
    name: &str,
    left: &str,
    right: &str,
) -> Option<i64> {
    let written = spg_sql::namespace::written_key_from_text(name.trim());
    let left = match left.trim() {
        l if l.eq_ignore_ascii_case("none") => String::new(),
        l => type_key(cat, l)?,
    };
    let right = type_key(cat, right.trim())?;
    let (key, _) = cat
        .operators_named(&written)
        .into_iter()
        .find(|((_, l, r), _)| *l == left && *r == right)?;
    cat.oid_of(
        spg_storage::OidClass::Operator,
        &spg_storage::operator_oid_key(key),
    )
    .map(i64::from)
}

/// The one user operator `'name'::regoper` names.
pub(crate) fn regoper_oid(cat: &spg_storage::Catalog, name: &str) -> Option<i64> {
    let written = spg_sql::namespace::written_key_from_text(name.trim());
    match cat.operators_named(&written).as_slice() {
        [(key, _)] => cat
            .oid_of(
                spg_storage::OidClass::Operator,
                &spg_storage::operator_oid_key(key),
            )
            .map(i64::from),
        _ => None,
    }
}

/// A user operator's name by its oid: with its argument types for
/// `regoperator`, bare for `regoper`.
pub(crate) fn operator_name(
    cat: &spg_storage::Catalog,
    oid: i64,
    with_args: bool,
) -> Option<String> {
    let k = cat.object_for_oid(spg_storage::OidClass::Operator, u32::try_from(oid).ok()?)?;
    let mut parts = k.split('\u{1f}');
    let key = (
        String::from(parts.next()?),
        String::from(parts.next()?),
        String::from(parts.next()?),
    );
    Some(if with_args {
        signature(cat, &key)
    } else {
        super::reached_name(cat, &key)
    })
}
