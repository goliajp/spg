//! A reg* value is an oid, and it reads as the object's name at the moment
//! it is read, as PostgreSQL's output functions write it: the new name after
//! a rename, qualified once the search path no longer reaches it, and the
//! number once the object is gone. A cell keeps the name it was written
//! with, so where a value becomes text it is named again, against the
//! catalog and roles the statement saw.
//!
//! What the naming reads is copied for the thread when a statement starts,
//! because a result is written out after the engine is let go. Copying costs
//! a catalog clone, so it is done only once a reg* column has been seen
//! (`spg_storage::reg_columns_seen`): before that every such value was made
//! by the statement itself and already carries its name.

use alloc::string::{String, ToString};

use spg_storage::{Catalog, Value};

use crate::eval::reg_types::RegScope;

mod built_in;
#[cfg(feature = "std")]
use crate::role_directory::RoleDirectory;
pub(crate) use built_in::{
    bare_built_in_name, built_in_name, built_in_regtype, built_in_shown_by_relation,
};

#[cfg(feature = "std")]
extern crate std;

/// Below this an oid is the system's: its objects are not renamed, and a
/// value naming one keeps the name it has.
const FIRST_USER_OID: i64 = 16_384;

#[cfg(feature = "std")]
struct Namer {
    cat: Catalog,
    roles: RoleDirectory,
}

#[cfg(feature = "std")]
std::thread_local! {
    static NAMER: core::cell::RefCell<Option<Namer>> = const { core::cell::RefCell::new(None) };
}

/// Copy what naming needs for this thread's statement, if anything can
/// need it.
#[cfg(feature = "std")]
pub(crate) fn install(engine: &crate::Engine) {
    let namer = spg_storage::reg_columns_seen().then(|| Namer {
        cat: engine.active_catalog().clone(),
        roles: RoleDirectory::of(engine),
    });
    NAMER.with(|n| *n.borrow_mut() = namer);
}

#[cfg(not(feature = "std"))]
pub(crate) fn install(_engine: &crate::Engine) {}

/// The text a reg* value reads as now; `None` for any other value, or when
/// there is nothing to name it against (it then reads as it was written).
#[cfg(feature = "std")]
pub fn reg_text(v: &Value<'_>) -> Option<String> {
    if !matches!(
        v,
        Value::RegClass(..) | Value::RegProc(..) | Value::RegType(..) | Value::Reg(..)
    ) {
        return None;
    }
    NAMER.with(|n| {
        let n = n.borrow();
        let n = n.as_ref()?;
        let scope = RegScope {
            cat: Some(&n.cat),
            engine: None,
            roles: Some(&n.roles),
        };
        named(v, scope)
    })
}

#[cfg(not(feature = "std"))]
pub fn reg_text(_v: &Value<'_>) -> Option<String> {
    None
}

fn named(v: &Value<'_>, scope: RegScope<'_>) -> Option<String> {
    let cat = scope.cat?;
    let (oid, now, was) = match v {
        Value::RegClass(oid, was) => (
            *oid,
            crate::system_catalog::relation_display_for_oid(cat, *oid),
            was,
        ),
        Value::RegType(oid, was) => (*oid, user_type(cat, *oid), was),
        Value::RegProc(oid, was) => (*oid, user_routine(cat, *oid), was),
        // a role's number is small, and one that is gone reads as it
        Value::Reg(spg_storage::RegKind::Role, oid, _) => {
            let role = spg_storage::RegKind::Role;
            let Value::Reg(_, _, now) = crate::eval::reg_types::from_oid(scope, role, *oid) else {
                return None;
            };
            return Some(now.to_string());
        }
        Value::Reg(kind, oid, was) => {
            let Value::Reg(_, _, now) = crate::eval::reg_types::from_oid(scope, *kind, *oid) else {
                return None;
            };
            let found = now.as_ref() != oid.to_string();
            (*oid, found.then(|| now.to_string()), was)
        }
        _ => return None,
    };
    if oid == 0 {
        return Some(was.to_string());
    }
    Some(match now {
        Some(now) => now,
        None if oid < FIRST_USER_OID => was.to_string(),
        None => oid.to_string(),
    })
}

/// A reg* value against text: an oid when the text is one, as PostgreSQL
/// reads `c = '1259'`; otherwise the name the value reads as now.
pub(crate) fn cmp_text(reg: &Value<'_>, text: &str) -> core::cmp::Ordering {
    let oid = match reg {
        Value::RegClass(o, _)
        | Value::RegProc(o, _)
        | Value::RegType(o, _)
        | Value::Reg(_, o, _) => *o,
        _ => 0,
    };
    let t = text.trim();
    if !t.is_empty()
        && t.bytes().all(|b| b.is_ascii_digit())
        && let Ok(n) = t.parse::<i64>()
    {
        return oid.cmp(&n);
    }
    let now = reg_text(reg).unwrap_or_else(|| crate::eval::value_to_text(reg));
    now.as_str().cmp(text)
}

/// A user type's name, its array type's, or a relation's row type's.
pub(crate) fn user_type(cat: &Catalog, oid: i64) -> Option<String> {
    let named = |class| cat.object_for_oid(class, u32::try_from(oid).ok()?);
    if let Some(key) = named(spg_storage::OidClass::Type) {
        return Some(visible_type(cat, key));
    }
    if let Some(key) = named(spg_storage::OidClass::ArrayType) {
        return Some(alloc::format!("{}[]", visible_type(cat, key)));
    }
    crate::system_catalog::row_types::row_type_name(cat, oid)
}

/// A user type's name, bare when the search path finds this type under it
/// (a built-in type of that name comes first, as `pg_catalog` does, unless
/// the path lists this type's schema before `pg_catalog`).
pub(crate) fn visible_type(cat: &Catalog, key: &str) -> String {
    let bare = spg_sql::namespace::bare_of(key);
    let ext = crate::system_catalog::extension_types::oid_of_name(cat, bare);
    // a relation's row type is reached as the relation is
    let reached = cat.user_type_on_path(bare).or_else(|| cat.path_key(bare));
    let visible = match shadows_built_in(cat, key) {
        Some(first) => first,
        None => {
            reached.as_deref() == Some(key)
                || ext.is_some()
                    && ext == cat.oid_of(spg_storage::OidClass::Type, key).map(i64::from)
        }
    };
    let q = crate::eval::strings::pg_quote_ident;
    if visible {
        q(bare)
    } else {
        // `public`'s key is the bare name
        alloc::format!("{}.{}", q(spg_sql::namespace::schema_of(key)), q(bare))
    }
}

/// For a user type or row type keyed `key` whose bare name is a built-in
/// type's, whether the name reaches it: only through a schema the search
/// path lists before `pg_catalog`, the first of them that holds a type of
/// that name, or the session's temporary schema where the path searches it
/// ahead of `pg_catalog`. `None` for a name no built-in type has in the
/// catalog (`int`).
pub(crate) fn shadows_built_in(cat: &Catalog, key: &str) -> Option<bool> {
    let bare = crate::sequence::names::logical_name(key);
    crate::system_catalog::builtin_type_oid(bare)?;
    Some(first_ahead_of_catalog(cat, bare).as_deref() == Some(key))
}

/// The key of the type or relation the bare type name `bare` reaches
/// before `pg_catalog`, if any.
fn first_ahead_of_catalog(cat: &Catalog, bare: &str) -> Option<String> {
    let temp = (!cat.temp_types_after_catalog())
        .then(|| cat.temp_name_for(bare))
        .flatten()
        .map(|m| cat.in_this_database(&m).into_owned())
        .filter(|k| cat.row_type_oid(k).is_some());
    let before = cat.schemas_before_catalog();
    let is_temp = |s: &String| s.eq_ignore_ascii_case("pg_temp");
    // not listed ahead of pg_catalog, pg_temp is searched first
    if temp.is_some() && !before.iter().any(is_temp) {
        return temp;
    }
    for s in &before {
        if is_temp(s) {
            if temp.is_some() {
                return temp;
            }
            continue;
        }
        let k = spg_sql::namespace::qualified_key(s, bare);
        if cat.typename_key(&k).is_some() || cat.row_type_oid(&k).is_some() {
            return Some(k);
        }
    }
    None
}

/// A value domain `key`'s CHECK `constraint` refuses, in PostgreSQL's
/// words: the domain named as the search path shows it, its schema carried
/// as the error's own field where a bare name does not hold it.
pub(crate) fn domain_check_error(cat: &Catalog, key: &str, constraint: &str) -> String {
    let d = visible_type(cat, key);
    with_domain_fields(
        alloc::format!("value for domain {d} violates check constraint \"{constraint}\""),
        &d,
        key,
    )
}

/// A NULL a NOT NULL domain refuses, named as [`domain_check_error`] names it.
pub(crate) fn domain_null_error(cat: &Catalog, key: &str) -> String {
    let d = visible_type(cat, key);
    with_domain_fields(
        alloc::format!("domain {d} does not allow null values"),
        &d,
        key,
    )
}

/// `msg` with the domain's schema as a field of its own, where a bare name
/// the path reaches does not say it; the name the message holds either way.
fn with_domain_fields(mut msg: String, shown: &str, key: &str) -> String {
    let (schema, name) = (
        spg_sql::namespace::schema_of(key),
        spg_sql::namespace::bare_of(key),
    );
    if crate::error_fields::qualified_parts(shown) != (String::from(schema), String::from(name)) {
        crate::error_fields::write_named(&mut msg, b's', schema);
    }
    msg
}

/// `<oid>::regproc` of a user function or aggregate: its name.
pub(crate) fn user_regproc(cat: &Catalog, v: &Value<'_>) -> Option<Value<'static>> {
    let oid = match v {
        Value::SmallInt(n) => i64::from(*n),
        Value::Int(n) => i64::from(*n),
        Value::BigInt(n) => *n,
        _ => return None,
    };
    user_routine(cat, oid).map(|name| Value::RegProc(oid, name.into()))
}

/// A user function's or aggregate's name: bare when the search path finds
/// this function, and only it, by that name, as `regprocin` would.
fn user_routine(cat: &Catalog, oid: i64) -> Option<String> {
    match crate::system_catalog::user_function_for_oid(cat, oid) {
        Some(f) => {
            let q = crate::eval::strings::pg_quote_ident;
            Some(match cat.functions_on_path(f.bare_name()).as_slice() {
                [only] if only.name == f.name => q(f.bare_name()),
                _ => alloc::format!("{}.{}", q(f.schema()), q(f.bare_name())),
            })
        }
        None => crate::system_catalog::aggregate_for_oid(cat, oid)
            .map(|a| spg_sql::namespace::display_key(&a.name)),
    }
}

#[cfg(all(test, feature = "std"))]
mod tests {
    /// The embedded no-parameter entry names as of its own statement, not
    /// the one before it.
    #[test]
    fn a_prepared_select_names_as_of_its_own_start() {
        let mut e = crate::Engine::new();
        for sql in [
            "CREATE TABLE t2 (x int)",
            "CREATE TABLE t (c regclass)",
            "INSERT INTO t VALUES ('t2')",
            "ALTER TABLE t2 RENAME TO t3",
        ] {
            e.execute(sql).unwrap();
        }
        let sel = e.prepare_select_streaming("SELECT c FROM t").unwrap().stmt;
        let r = e.execute_prepared_select_no_params(&sel, crate::CancelToken::none());
        let Ok(crate::QueryResult::Rows { rows, .. }) = r else {
            panic!("{r:?}");
        };
        assert_eq!(crate::eval::value_to_text(&rows[0].values[0]), "t3");
    }
}
