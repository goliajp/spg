//! A built-in function's row in `pg_proc`, built from the tables that
//! describe it; `pg_get_functiondef` reads a built-in from the same row.

use super::*;

/// PG's columns, as ORMs and pgAdmin's function browser read them.
pub(crate) fn pg_proc_schema() -> Vec<ColumnSchema> {
    alloc::vec![
        ColumnSchema::new("oid", DataType::Oid, false),
        ColumnSchema::new("proname", DataType::Name, false),
        ColumnSchema::new("pronamespace", DataType::Oid, false),
        ColumnSchema::new("proowner", DataType::Oid, false),
        ColumnSchema::new("prolang", DataType::Oid, false),
        ColumnSchema::new("procost", DataType::Real, false),
        ColumnSchema::new("prorows", DataType::Real, false),
        ColumnSchema::new("provariadic", DataType::Oid, false),
        // a planner-support function, a `regproc` printing `-` for none: pg_dump tests the text
        // against "-", and the number 0 it read once became `SUPPORT 0`, which no restore accepts
        ColumnSchema::new("prosupport", DataType::RegProc, false),
        ColumnSchema::new("prokind", DataType::Char1, false),
        ColumnSchema::new("prosecdef", DataType::Bool, false),
        ColumnSchema::new("proleakproof", DataType::Bool, false),
        ColumnSchema::new("proisstrict", DataType::Bool, false),
        ColumnSchema::new("proretset", DataType::Bool, false),
        ColumnSchema::new("provolatile", DataType::Char1, false),
        ColumnSchema::new("proparallel", DataType::Char1, false),
        ColumnSchema::new("pronargs", DataType::SmallInt, false),
        ColumnSchema::new("pronargdefaults", DataType::SmallInt, false),
        ColumnSchema::new("prorettype", DataType::Oid, false),
        // v7.39.11 — PG's own type; see the row builder below.
        ColumnSchema::new("proargtypes", DataType::OidVector, false),
        ColumnSchema::new("proallargtypes", DataType::OidArray, true),
        ColumnSchema::new("proargmodes", DataType::Char1Array, true),
        // clients that offer named-argument calls read the names here
        ColumnSchema::new("proargnames", DataType::TextArray, true),
        ColumnSchema::new("proargdefaults", DataType::PgNodeTree, true),
        ColumnSchema::new("protrftypes", DataType::OidArray, true),
        ColumnSchema::new("prosrc", DataType::Text, false),
        ColumnSchema::new("probin", DataType::Text, true),
        ColumnSchema::new("prosqlbody", DataType::PgNodeTree, true),
        ColumnSchema::new("proconfig", DataType::TextArray, true),
        // v7.39 (read01 round 61) — the function ACL. NULL means PG's default:
        // PUBLIC may EXECUTE.
        ColumnSchema::new("proacl", DataType::AclItemArray, true),
    ]
}

/// The row of the built-in `oid`, a conversion function among them.
pub(crate) fn row_of(cat: &Catalog, oid: i64) -> Option<Row<'static>> {
    let roles = RoleDirectory::for_shape_only();
    match listed().find(|p| p.0 == oid) {
        Some(p) => row(cat, &roles, p),
        None => pg_conversion::proc_rows().find(|r| r.values.first() == Some(&Value::BigInt(oid))),
    }
}

/// Every built-in `pg_proc` lists, as `(oid, name, kind, nargs, rettype)`:
/// the main lists, then the set-returning ones they leave out.
pub(crate) fn listed() -> impl Iterator<Item = (i64, &'static str, &'static str, i32, i64)> {
    let listed = |oid: i64| PG_PROC_FUNCS.iter().any(|f| f.0 == oid);
    let unlisted = (srf_procs::SRFS.iter())
        .filter(move |s| !listed(s.oid))
        .map(|s| (s.oid, s.name, "f", s.nargs, s.rettype));
    function_oids::listed_procs().copied().chain(unlisted)
}

/// The row of one built-in; `None` for one taken over by a user function,
/// or supplied by an extension not installed.
pub(crate) fn row(
    cat: &Catalog,
    roles: &RoleDirectory,
    (oid, name, kind, nargs, rettype): (i64, &'static str, &'static str, i32, i64),
) -> Option<Row<'static>> {
    let builtin_acl =
        |oid, name| crate::acl::builtin_functions::builtin_proacl(cat, oid, name, roles);
    // provolatile 'v' for the names below and trigger functions, 's'
    // selectivity, else 'i'
    let volatile_names: &[&str] = &[
        "now",
        "random",
        "gen_random_uuid",
        "current_database",
        "current_user",
        "session_user",
        "current_schema",
    ];
    let srf = srf_procs::find(oid);
    let (nargs, rettype) = srf.map_or((nargs, rettype), |s| (s.nargs, s.rettype));
    // one taken over is listed as the function it became
    if cat.builtin_hidden(
        spg_storage::OidClass::Function,
        u32::try_from(oid).unwrap_or(0),
    ) {
        return None;
    }
    // a function an extension supplies is listed once the extension is
    // installed, in the schema it went into, as calling it agrees
    let extension_schema = match crate::extension::supplying_extension(name) {
        None => None,
        Some(ext) => match cat
            .extensions()
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(ext))
        {
            None => return None,
            Some((_, schema)) => Some(schema_oid(cat, schema)),
        },
    };
    let provolatile: &str = if let Some(s) = srf {
        s.volatile
    } else if volatile_names.contains(&name)
        || (rettype == 2279 && nargs == 0)
        || lo_procs::FUNCS.iter().any(|f| f.0 == oid)
    {
        "v"
    } else if selectivity_procs::FUNCS.iter().any(|f| f.0 == oid) {
        "s"
    } else {
        "i"
    };
    let prorows: f64 = srf.map_or(0.0, |s| f64::from(s.rows));
    // PostgreSQL's own volatility, parallel safety and strictness, where they are known
    let known = implemented_procs::attrs(oid);
    let meta = proc_argmeta::of(oid);
    let [all_types, modes, names, defaults] = proc_args::builtin_meta(meta);
    let pg =
        (proc_attrs::of(oid).or(known.map(|k| (k.0, k.1)))).or_else(|| variadic_procs::attrs(oid));
    let extra = proc_extra::of(oid);
    // proargtypes — PG 18.6's own list for a built-in; SPG's own
    // functions (pg_spg) have none measured and keep N zeros.
    let arg_count = if nargs < 0 { 0 } else { nargs };
    let argtypes: Vec<u32> = srf
        .map(|s| s.args)
        .or(proc_argtypes::proc_argtypes(oid))
        .map_or_else(
            || alloc::vec![0; usize::try_from(arg_count).unwrap_or(0)],
            <[u32]>::to_vec,
        );
    Some(Row::new(alloc::vec![
        Value::BigInt(oid),
        Value::text::<String>(name.into()),
        // v7.39 (round 661) — `pg_catalog` only for what PG18 really
        // has; SPG's own surface goes to `pg_spg`. 9.0.0 — and an
        // extension's goes to the schema it was installed into, which
        // is where PG 18.6 puts it.
        Value::BigInt(match extension_schema {
            Some(ns) => ns,
            None if SPG_ONLY_PROCS.contains(&name) => 13500,
            None if in_information_schema(oid) => spg_sql::catalog_registry::INFORMATION_SCHEMA_OID,
            None => 11,
        }),
        Value::BigInt(10),                        // proowner
        Value::BigInt(extra.map_or(12, |e| e.4)), // prolang
        Value::Real(extra.map_or(1.0, |e| e.2)),  // procost
        Value::Real(prorows as f32),              // prorows
        Value::BigInt(meta.map_or(0, |m| m.1)),   // provariadic
        extra.map_or(Value::RegProc(0, "-".into()), |e| Value::RegProc(
            e.5.0,
            e.5.1.into()
        )),
        char1(kind),                             // prokind
        Value::Bool(false),                      // prosecdef
        Value::Bool(extra.is_some_and(|e| e.3)), // proleakproof
        Value::Bool(known.map_or_else(|| proc_strict::builtin_is_strict(oid), |k| k.2)),
        Value::Bool(srf.is_some()), // proretset
        pg.map_or_else(|| char1(provolatile), |k| Value::Char1(k.0)),
        match extra {
            Some(e) => Value::Char1(e.6 as u8),
            None => pg.map_or_else(|| char1("s"), |k| Value::Char1(k.1)),
        },
        Value::SmallInt(i16::try_from(nargs.max(0)).unwrap_or(i16::MAX)),
        Value::SmallInt(meta.map_or(0, |m| m.2)), // pronargdefaults
        Value::BigInt(rettype),
        Value::OidVector(argtypes),
        all_types,
        modes,
        names,
        defaults,
        Value::Null,                                               // protrftypes
        Value::text::<String>(extra.map_or(name, |e| e.1).into()), // prosrc
        Value::Null,                                               // probin
        Value::Null,                                               // prosqlbody
        Value::Null,                                               // proconfig
        crate::acl::list::render(builtin_acl(oid, name).as_deref())
            .map_or(Value::Null, crate::acl::list::acl_value),
    ]))
}

/// The helpers PostgreSQL keeps in `information_schema`, not on the search
/// path, which it numbers in one run.
pub(crate) fn in_information_schema(oid: i64) -> bool {
    (13_294..=13_305).contains(&oid)
}

/// The name a regproc shows for the built-in `name`: qualified when the
/// search path does not reach it.
pub(crate) fn shown(oid: i64, name: &str) -> String {
    if in_information_schema(oid) {
        alloc::format!("information_schema.{name}")
    } else {
        String::from(name)
    }
}
