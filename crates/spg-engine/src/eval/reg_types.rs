//! Input and output of the reg* types in [`RegKind`]: a name (or an oid in
//! digits) to its oid, an oid to its name. `-` is oid 0, rendered `-`; an
//! oid naming nothing renders as its number.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_storage::{Catalog, RegKind, Value};

use super::strings::pg_quote_ident;
use crate::Engine;
use crate::eval::EvalError;

/// What resolution can see.
#[derive(Clone, Copy)]
pub(crate) struct RegScope<'a> {
    pub cat: Option<&'a Catalog>,
    pub engine: Option<&'a Engine>,
}

fn fail(detail: String) -> EvalError {
    EvalError::TypeMismatch { detail }
}

/// An identifier as written: quoted keeps its case, unquoted folds.
fn ident(s: &str) -> String {
    let s = s.trim();
    match s.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
        Some(inner) => inner.replace("\"\"", "\""),
        None => s.to_ascii_lowercase(),
    }
}

/// The last part of a possibly schema-qualified name.
fn unqualified(s: &str) -> &str {
    let s = s.trim();
    s.rsplit_once('.')
        .filter(|(_, n)| !n.is_empty())
        .map_or(s, |(_, n)| n)
}

fn type_oid(name: &str) -> Option<i64> {
    let n = name.trim();
    if n.eq_ignore_ascii_case("none") {
        return Some(0);
    }
    let canonical = crate::conversions::regtype_canonical_name(n)?;
    crate::conversions::regtype_name_to_oid(&canonical)
}

fn type_name(oid: i64) -> String {
    if oid == 0 {
        return String::from("NONE");
    }
    crate::conversions::regtype_oid_to_name_owned(oid).unwrap_or_else(|| oid.to_string())
}

/// `name(a, b)` split into the name and its argument list.
fn with_args(s: &str) -> Result<(&str, Vec<&str>), EvalError> {
    let Some((name, rest)) = s.trim().split_once('(') else {
        return Err(fail(String::from("expected a left parenthesis")));
    };
    let Some(args) = rest.trim_end().strip_suffix(')') else {
        return Err(fail(String::from("expected a right parenthesis")));
    };
    let args = if args.trim().is_empty() {
        Vec::new()
    } else {
        args.split(',').map(str::trim).collect()
    };
    Ok((name.trim(), args))
}

/// A `pg_catalog` table's `(oid, name)` rows, from its synthesis.
fn named_rows(rows: &[spg_storage::Row<'static>]) -> Vec<(i64, String)> {
    rows.iter()
        .filter_map(|r| match (&r.values[0], &r.values[1]) {
            (Value::BigInt(o), Value::Text(n)) => Some((*o, n.to_string())),
            _ => None,
        })
        .collect()
}

fn catalog_rows(scope: RegScope, kind: RegKind) -> Vec<(i64, String)> {
    let empty = Catalog::new();
    let cat = scope.cat.unwrap_or(&empty);
    let rows = match kind {
        RegKind::Config => {
            let roles = crate::role_directory::RoleDirectory::for_shape_only();
            crate::system_catalog::synth_pg_ts_config(cat, &roles).1
        }
        RegKind::Dictionary => crate::system_catalog::synth_pg_ts_dict(cat).1,
        _ => {
            let roles = crate::role_directory::RoleDirectory::for_shape_only();
            crate::system_catalog::synth_pg_collation(cat, &roles).1
        }
    };
    named_rows(&rows)
}

/// `'…'::kind`, PostgreSQL's input function for it.
pub(crate) fn from_text(
    scope: RegScope,
    kind: RegKind,
    s: &str,
) -> Result<Value<'static>, EvalError> {
    let t = s.trim();
    // `-` is oid 0, except to the operator types, where it is an operator
    let operator = matches!(kind, RegKind::Oper | RegKind::Operator);
    if t == "-" && !operator {
        return Ok(Value::Reg(kind, 0, "-".into()));
    }
    if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) {
        let oid = t
            .parse::<i64>()
            .map_err(|_| fail(alloc::format!("oid \"{t}\" is out of range")))?;
        return Ok(from_oid(scope, kind, oid));
    }
    let found = match kind {
        RegKind::Namespace => {
            let name = ident(t);
            let oid = crate::system_catalog::builtin_schema_oid(&name)
                .map(i64::from)
                .or_else(|| {
                    let cat = scope.cat?;
                    cat.oid_of(spg_storage::OidClass::Schema, &name)
                        .map(i64::from)
                });
            oid.ok_or_else(|| fail(alloc::format!("schema \"{name}\" does not exist")))?
        }
        RegKind::Role => {
            let name = ident(t);
            scope
                .engine
                .and_then(|e| crate::role_directory::RoleDirectory::of(e).oid_of(&name))
                .ok_or_else(|| fail(alloc::format!("role \"{name}\" does not exist")))?
        }
        RegKind::Collation if let Some(engine) = scope.engine => {
            engine.regcollation_oid(t, ident).map_err(fail)?
        }
        RegKind::Config if let Some(engine) = scope.engine => {
            engine.regconfig_oid(t).map_err(fail)?
        }
        RegKind::Config | RegKind::Dictionary | RegKind::Collation => {
            let name = ident(unqualified(t));
            let hit = catalog_rows(scope, kind)
                .into_iter()
                .find(|(_, n)| *n == name);
            let Some((oid, _)) = hit else {
                return Err(fail(match kind {
                    RegKind::Config => format!("text search configuration \"{t}\" does not exist"),
                    RegKind::Dictionary => format!("text search dictionary \"{t}\" does not exist"),
                    _ => format!("collation \"{name}\" for encoding \"UTF8\" does not exist"),
                }));
            };
            oid
        }
        RegKind::Oper => {
            let sym: String = t.chars().filter(|c| !c.is_whitespace()).collect();
            let hits: Vec<i64> = crate::system_catalog::builtin_operators()
                .filter(|(_, n, ..)| *n == sym)
                .map(|(oid, ..)| oid)
                .collect();
            match hits.as_slice() {
                [oid] => *oid,
                [] => return Err(fail(alloc::format!("operator does not exist: {t}"))),
                _ => return Err(fail(alloc::format!("more than one operator named {sym}"))),
            }
        }
        RegKind::Operator => {
            let (name, args) = with_args(t)?;
            let [left, right] = args.as_slice() else {
                return Err(fail(String::from("expected two type names")));
            };
            let known = |a: &str| {
                type_oid(a).ok_or_else(|| fail(alloc::format!("type \"{a}\" does not exist")))
            };
            let (l, r) = (Some(known(left)?), Some(known(right)?));
            let hit = crate::system_catalog::builtin_operators()
                .find(|(_, n, lo, ro)| *n == name && Some(*lo) == l && Some(*ro) == r);
            match hit {
                Some((oid, ..)) => oid,
                None => return Err(fail(alloc::format!("operator does not exist: {t}"))),
            }
        }
        RegKind::Procedure => procedure_oid(scope, t)?,
    };
    Ok(from_oid(scope, kind, found))
}

/// A function by signature: a user function on the search path, else a
/// built-in.
fn procedure_oid(scope: RegScope, t: &str) -> Result<i64, EvalError> {
    let (name, args) = with_args(t)?;
    let missing = || fail(alloc::format!("function \"{t}\" does not exist"));
    let mut want: Vec<i64> = Vec::with_capacity(args.len());
    for a in &args {
        want.push(type_oid(a).ok_or_else(|| fail(alloc::format!("type \"{a}\" does not exist")))?);
    }
    if let Some(cat) = scope.cat {
        let canonical: Vec<String> = want.iter().map(|o| type_name(*o)).collect();
        let sig = canonical.join(",");
        let written = spg_sql::namespace::key_from_text(name);
        if let Some(f) = cat
            .functions_on_path(&written)
            .into_iter()
            .find(|f| crate::system_catalog::canonical_arg_types(&f.args_repr) == sig)
        {
            return crate::system_catalog::function_oid_by_signature(cat, &f.name, &sig)
                .ok_or_else(missing);
        }
    }
    let bare = ident(unqualified(name));
    crate::system_catalog::builtin_procs()
        .filter(|(_, n)| *n == bare)
        .map(|(oid, _)| oid)
        .find(|oid| {
            crate::system_catalog::builtin_argtypes(*oid).is_some_and(|a| {
                a.len() == want.len() && a.iter().zip(&want).all(|(x, y)| i64::from(*x) == *y)
            })
        })
        .ok_or_else(missing)
}

/// `oid::kind`: the name it renders as, or its number.
pub(crate) fn from_oid(scope: RegScope, kind: RegKind, oid: i64) -> Value<'static> {
    let shown = if oid == 0 {
        let operator = matches!(kind, RegKind::Oper | RegKind::Operator);
        Some(String::from(if operator { "0" } else { "-" }))
    } else {
        name_of(scope, kind, oid)
    };
    Value::Reg(kind, oid, shown.unwrap_or_else(|| oid.to_string()).into())
}

fn name_of(scope: RegScope, kind: RegKind, oid: i64) -> Option<String> {
    match kind {
        RegKind::Namespace => {
            let name = match scope.cat {
                Some(cat) => crate::system_catalog::schema_name_for_oid(cat, oid)?,
                None => crate::system_catalog::schema_name_for_oid(&Catalog::new(), oid)?,
            };
            Some(pg_quote_ident(&name))
        }
        RegKind::Role => Some(pg_quote_ident(&scope.engine?.role_name_for_oid(oid)?)),
        RegKind::Collation if let Some(e) = scope.engine => e.regcollation_name(oid),
        RegKind::Config if let Some(e) = scope.engine => e.regconfig_name(oid),
        RegKind::Config | RegKind::Dictionary | RegKind::Collation => catalog_rows(scope, kind)
            .into_iter()
            .find(|(o, _)| *o == oid)
            .map(|(_, n)| pg_quote_ident(&n)),
        // qualified when the bare name would not come back to this one
        RegKind::Oper => {
            let (_, name, ..) =
                crate::system_catalog::builtin_operators().find(|(o, ..)| *o == oid)?;
            let same = crate::system_catalog::builtin_operators().filter(|(_, n, ..)| *n == name);
            Some(if same.count() > 1 {
                alloc::format!("pg_catalog.{name}")
            } else {
                name.to_string()
            })
        }
        RegKind::Operator => crate::system_catalog::builtin_operators()
            .find(|(o, ..)| *o == oid)
            .map(|(_, n, l, r)| alloc::format!("{n}({},{})", type_name(l), type_name(r))),
        RegKind::Procedure => {
            if let Some(f) = scope
                .cat
                .and_then(|c| crate::system_catalog::user_function_for_oid(c, oid))
            {
                return Some(alloc::format!(
                    "{}({})",
                    spg_sql::namespace::display_key(&f.name),
                    crate::system_catalog::canonical_arg_types(&f.args_repr)
                ));
            }
            let (_, name) = crate::system_catalog::builtin_procs().find(|(o, _)| *o == oid)?;
            let args = crate::system_catalog::builtin_argtypes(oid)?;
            let args: Vec<String> = args.iter().map(|a| type_name(i64::from(*a))).collect();
            Some(alloc::format!("{name}({})", args.join(",")))
        }
    }
}

/// A cast to `kind` of any value: text resolves by name, a number is an
/// oid, a reg value keeps its oid; `None` for a value that does not cast.
pub(crate) fn cast(
    scope: RegScope,
    kind: RegKind,
    v: &Value<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    Some(match v {
        Value::Null => Ok(Value::Null),
        Value::Text(s) => from_text(scope, kind, s),
        Value::Int(n) => Ok(from_oid(scope, kind, i64::from(*n))),
        Value::BigInt(n) => Ok(from_oid(scope, kind, *n)),
        Value::SmallInt(n) => Ok(from_oid(scope, kind, i64::from(*n))),
        Value::Reg(k, oid, name) if *k == kind => Ok(Value::Reg(kind, *oid, name.clone())),
        Value::RegClass(oid, _)
        | Value::RegType(oid, _)
        | Value::RegProc(oid, _)
        | Value::Reg(_, oid, _) => Ok(from_oid(scope, kind, *oid)),
        _ => return None,
    })
}
