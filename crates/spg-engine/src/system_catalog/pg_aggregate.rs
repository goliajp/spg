//! The aggregates `CREATE AGGREGATE` made: their `pg_proc` rows and
//! `pg_aggregate`, after the built-in aggregates' rows.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{AggregateDef, Catalog, ColumnSchema, DataType, OidClass, Row, Value};

use super::{char1, namespace_oid_for_relname};
use crate::role_directory::RoleDirectory;

/// A type's oid by name; 0 for one there is none for.
fn type_oid(name: &str) -> i64 {
    crate::conversions::regtype_canonical_name(name)
        .and_then(|c| crate::conversions::regtype_name_to_oid(&c))
        .unwrap_or(0)
}

fn arg_types(def: &AggregateDef) -> Vec<String> {
    spg_storage::signature::identity_types(&def.args_repr)
}

/// The aggregates oldest first, as PostgreSQL's catalogs list them.
fn by_oid(cat: &Catalog) -> Vec<&AggregateDef> {
    let mut defs: Vec<&AggregateDef> = cat.aggregates().collect();
    defs.sort_by_key(|d| oid_of(cat, &d.key()));
    defs
}

fn oid_of(cat: &Catalog, key: &str) -> i64 {
    cat.oid_of(OidClass::Function, key).map_or(0, i64::from)
}

/// A function by key as a `regproc` shows it — with its schema when
/// another schema's, or when `public` is off the path — `-` for none.
fn regproc(cat: &Catalog, key: Option<&str>, hidden: bool) -> Value<'static> {
    match key.and_then(|k| cat.functions().get(k).map(|f| (k, f))) {
        Some((k, f)) => {
            let shown = crate::qualify::user_object_name(&f.name, hidden);
            Value::RegProc(oid_of(cat, k), shown.into())
        }
        None => builtin_regproc(cat, key),
    }
}

/// A built-in support function as `regproc` shows it: qualified when
/// PostgreSQL has more than one function of that name.
fn builtin_regproc(cat: &Catalog, key: Option<&str>) -> Value<'static> {
    let Some(f) = key.and_then(|k| crate::aggregate::user::support(cat, k)) else {
        return Value::RegProc(0, "-".into());
    };
    let bare = spg_sql::namespace::bare_of(&f.name);
    let mut named = super::PG_PROC_FUNCS.iter().filter(|(_, n, ..)| *n == bare);
    let oid = named.next().map_or(0, |p| p.0);
    let shown = if named.next().is_some() {
        alloc::format!("pg_catalog.{bare}")
    } else {
        String::from(bare)
    };
    Value::RegProc(oid, shown.into())
}

/// A support function an attribute names, by name.
fn named_support(cat: &Catalog, def: &AggregateDef, hidden: bool, attr: &str) -> Value<'static> {
    let name = def.options.iter().find(|(k, _)| k == attr).map(|(_, v)| v);
    let key = name.and_then(|n| {
        cat.functions_on_path(n)
            .first()
            .map(|f| spg_storage::function_signature_key(&f.name, &f.args_repr))
    });
    regproc(cat, key.as_deref(), hidden)
}

/// `'name'::regproc` or `'name(types)'::regprocedure` naming a user
/// aggregate.
pub(crate) fn aggregate_regproc(
    cat: &Catalog,
    written: &str,
    args: Option<&str>,
) -> Option<Value<'static>> {
    let aggs = cat.aggregates_on_path(written);
    let def = match args {
        Some(a) => {
            let want = super::canonical_arg_types(&alloc::format!("({a})"));
            aggs.into_iter()
                .find(|d| super::canonical_arg_types(&d.args_repr) == want)?
        }
        None => match aggs.as_slice() {
            [one] => one,
            _ => return None,
        },
    };
    let name = spg_sql::namespace::display_key(&def.name);
    let shown = match args {
        Some(_) => alloc::format!("{name}({})", super::canonical_arg_types(&def.args_repr)),
        None => name,
    };
    Some(Value::RegProc(oid_of(cat, &def.key()), shown.into()))
}

/// The user aggregate numbered `oid`.
pub(crate) fn aggregate_for_oid(cat: &Catalog, oid: i64) -> Option<&AggregateDef> {
    let key = cat.object_for_oid(OidClass::Function, u32::try_from(oid).ok()?)?;
    cat.aggregate(key)
}

/// `oid::regprocedure` of a user function or aggregate: `name(types)`.
pub(crate) fn routine_signature(cat: &Catalog, oid: i64) -> Option<String> {
    let builtin = |o: i64| {
        crate::conversions::regtype_oid_to_name_owned(o).unwrap_or_else(|| alloc::format!("{o}"))
    };
    if let Some(s) = super::extension_procs::signature_text(cat, oid, builtin) {
        return Some(s);
    }
    let (name, args, visible) = match super::user_function_for_oid(cat, oid) {
        // bare when the search path reaches this one by its bare name
        Some(f) => {
            let types = spg_storage::signature::identity_types(&f.args_repr);
            let on_path = cat.functions_on_path(f.bare_name());
            let reached = on_path.iter().any(|g| {
                g.name == f.name && spg_storage::signature::identity_types(&g.args_repr) == types
            });
            (&f.name, &f.args_repr, Some(reached))
        }
        None => aggregate_for_oid(cat, oid).map(|a| (&a.name, &a.args_repr, None))?,
    };
    let q = crate::eval::strings::pg_quote_ident;
    let bare = spg_sql::namespace::bare_of(name);
    let name = match visible {
        Some(true) => q(bare),
        Some(false) => alloc::format!("{}.{}", q(spg_sql::namespace::schema_of(name)), q(bare)),
        None => spg_sql::namespace::display_key(name),
    };
    let types: Vec<String> = spg_storage::signature::identity_types(args)
        .iter()
        .map(|t| super::shown_type_word(cat, t))
        .collect();
    Some(alloc::format!("{name}({})", types.join(",")))
}

/// `pg_get_function_arguments` of an aggregate: its types, or `*`.
pub(crate) fn aggregate_arguments(def: &AggregateDef) -> String {
    let types = arg_types(def);
    if types.is_empty() {
        return String::from("*");
    }
    types
        .iter()
        .map(|t| crate::drop_routine::shown_type(t))
        .collect::<Vec<_>>()
        .join(", ")
}

/// `pg_get_function_result` of an aggregate.
pub(crate) fn aggregate_result(cat: &Catalog, def: &AggregateDef) -> String {
    let finalfunc = def.finalfunc.as_deref();
    let returns = finalfunc.and_then(|k| crate::aggregate::user::support(cat, k));
    crate::drop_routine::shown_type(returns.as_ref().map_or(&def.stype, |f| &f.returns))
}

/// One `pg_proc` row per user aggregate, in `synth_pg_proc`'s columns.
pub(super) fn proc_rows<'a>(
    cat: &'a Catalog,
    roles: &'a RoleDirectory,
) -> impl Iterator<Item = Row<'static>> + 'a {
    by_oid(cat).into_iter().map(move |def| {
        let types = arg_types(def);
        let returns = aggregate_result(cat, def);
        let parallel = match def.options.iter().find(|(k, _)| k == "parallel") {
            Some((_, p)) if p.eq_ignore_ascii_case("safe") => "s",
            Some((_, p)) if p.eq_ignore_ascii_case("restricted") => "r",
            _ => "u",
        };
        Row::new(alloc::vec![
            Value::BigInt(oid_of(cat, &def.key())),
            Value::text(String::from(spg_sql::namespace::bare_of(&def.name))),
            Value::BigInt(namespace_oid_for_relname(cat, &def.name)),
            Value::BigInt(roles.owner_oid(def.owner.as_deref())),
            Value::BigInt(12), // prolang internal
            Value::Real(1.0),
            Value::Real(0.0),
            Value::BigInt(0),
            Value::RegProc(0, "-".into()),
            char1("a"),
            Value::Bool(false),
            Value::Bool(false),
            Value::Bool(false),
            Value::Bool(false),
            char1("i"),
            char1(parallel),
            Value::SmallInt(i16::try_from(types.len()).unwrap_or(i16::MAX)),
            Value::SmallInt(0),
            Value::BigInt(type_oid(&returns)),
            Value::OidVector(
                types
                    .iter()
                    .map(|t| u32::try_from(type_oid(t)).unwrap_or(0))
                    .collect()
            ),
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null,
            Value::text("aggregate_dummy"),
            Value::Null,
            Value::Null,
            Value::Null,
            // proacl
            u32::try_from(oid_of(cat, &def.key()))
                .ok()
                .and_then(|oid| crate::acl::list::render(cat.object_acl_of(b'a', oid)))
                .map_or(Value::Null, crate::acl::list::acl_value),
        ])
    })
}

pub(crate) fn synth_pg_aggregate(
    cat: &Catalog,
    hidden: bool,
) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    let procs = [
        "aggtransfn",
        "aggfinalfn",
        "aggcombinefn",
        "aggserialfn",
        "aggdeserialfn",
        "aggmtransfn",
        "aggminvtransfn",
        "aggmfinalfn",
    ];
    let mut schema = alloc::vec![ColumnSchema::new("aggfnoid", DataType::RegProc, false)];
    schema.push(ColumnSchema::new("aggkind", DataType::Char1, false));
    schema.push(ColumnSchema::new(
        "aggnumdirectargs",
        DataType::SmallInt,
        false,
    ));
    for p in procs {
        schema.push(ColumnSchema::new(p, DataType::RegProc, false));
    }
    for (name, ty) in [
        ("aggfinalextra", DataType::Bool),
        ("aggmfinalextra", DataType::Bool),
        ("aggfinalmodify", DataType::Char1),
        ("aggmfinalmodify", DataType::Char1),
        ("aggsortop", DataType::Oid),
        ("aggtranstype", DataType::Oid),
        ("aggtransspace", DataType::Int),
        ("aggmtranstype", DataType::Oid),
        ("aggmtransspace", DataType::Int),
    ] {
        schema.push(ColumnSchema::new(name, ty, false));
    }
    schema.push(ColumnSchema::new("agginitval", DataType::Text, true));
    schema.push(ColumnSchema::new("aggminitval", DataType::Text, true));
    let users = by_oid(cat).into_iter().map(|def| {
        let opt = |k: &str| def.options.iter().find(|(o, _)| o == k).map(|(_, v)| v);
        let modify = |k: &str| match opt(k).map(|v| v.to_ascii_lowercase()) {
            Some(v) if v == "shareable" => char1("s"),
            Some(v) if v == "read_write" => char1("w"),
            _ => char1("r"),
        };
        let space = |k: &str| opt(k).and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
        let key = def.key();
        Row::new(alloc::vec![
            Value::RegProc(
                oid_of(cat, &key),
                crate::qualify::user_object_name(&def.name, hidden).into()
            ),
            char1("n"),
            Value::SmallInt(0),
            regproc(cat, Some(&def.sfunc), hidden),
            regproc(cat, def.finalfunc.as_deref(), hidden),
            named_support(cat, def, hidden, "combinefunc"),
            named_support(cat, def, hidden, "serialfunc"),
            named_support(cat, def, hidden, "deserialfunc"),
            named_support(cat, def, hidden, "msfunc"),
            named_support(cat, def, hidden, "minvfunc"),
            named_support(cat, def, hidden, "mfinalfunc"),
            Value::Bool(def.finalfunc_extra),
            Value::Bool(opt("mfinalfunc_extra").is_some()),
            modify("finalfunc_modify"),
            modify("mfinalfunc_modify"),
            Value::BigInt(0),
            Value::BigInt(type_oid(&def.stype)),
            Value::Int(space("sspace")),
            Value::BigInt(opt("mstype").map_or(0, |t| type_oid(t))),
            Value::Int(space("msspace")),
            def.initcond.clone().map_or(Value::Null, Value::text),
            opt("minitcond").cloned().map_or(Value::Null, Value::text),
        ])
    });
    let rows = super::builtin_aggregates::rows().chain(users).collect();
    (schema, rows)
}
