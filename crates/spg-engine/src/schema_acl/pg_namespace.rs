//! `pg_namespace`, and the initial privileges `pg_init_privs` records for
//! the schemas initdb makes.

use alloc::vec::Vec;

use spg_storage::{Catalog, ColumnSchema, DataType, Row, Value};

use crate::system_catalog::{TEMP_NS_OID_BASE, TEMP_TOAST_NS_OID_BASE, user_schema_oid};

/// `pg_catalog.pg_namespace`: PostgreSQL's own schemas, `pg_spg`, every
/// schema made here and each session's `pg_temp_N`.
pub(crate) fn synth_pg_namespace(
    cat: &Catalog,
    dir: &crate::role_directory::RoleDirectory,
) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    // 8.0.3 — `public` belongs to `pg_database_owner` (6171), as in every
    // PostgreSQL since 15; the other schemas to the bootstrap superuser.
    // It read 10, so `pg_dump` wrote `ALTER SCHEMA public OWNER TO
    // postgres` and a GRANT/REVOKE block for an owner PostgreSQL does not
    // have.
    let schema = alloc::vec![
        ColumnSchema::new("oid", DataType::Oid, false),
        ColumnSchema::new("nspname", DataType::Name, false),
        ColumnSchema::new("nspowner", DataType::Oid, false),
        // v7.39 (read01 round 60) — the schema ACL. Never NULL for `public`:
        // PG ships it with PUBLIC holding USAGE (but NOT create).
        ColumnSchema::new("nspacl", DataType::AclItemArray, true),
    ];
    // 9.2.0 — owners and ACLs are recorded per schema.
    let owner = |name: &str| Value::BigInt(crate::schema_acl::schema_owner_oid(cat, dir, name));
    let acl = |name: &str| {
        crate::schema_acl::render_nspacl(cat, dir, name)
            .map_or(Value::Null, crate::acl::list::acl_value)
    };
    // v7.38.14 — every session that owns a temporary relation also owns a
    // `pg_temp_N` namespace, and `pg_class.relnamespace` now points at it.
    // Without the matching row the join simply drops those relations, which
    // would trade one wrong answer for a missing one. Derived from the
    // catalog's own names rather than tracked separately, so a namespace
    // cannot outlive the objects that put it here.
    let mut temp_ns: alloc::vec::Vec<u32> = cat
        .table_names()
        .iter()
        .filter_map(|n| crate::Engine::temp_session_of(n.as_str()))
        .chain(
            cat.sequences_all()
                .keys()
                .filter_map(|n| crate::Engine::temp_session_of(n)),
        )
        .chain(
            cat.views_all()
                .keys()
                .filter_map(|n| crate::Engine::temp_session_of(n)),
        )
        .collect();
    // and every namespace a session has used, which stays for the next one in the slot
    temp_ns.extend(cat.temp_slots().keys());
    temp_ns.sort_unstable();
    temp_ns.dedup();
    let mut rows = alloc::vec![
        Row::new(alloc::vec![
            Value::BigInt(11),
            Value::text("pg_catalog"),
            owner("pg_catalog"),
            acl("pg_catalog"),
        ]),
        Row::new(alloc::vec![
            Value::BigInt(99),
            Value::text("pg_toast"),
            Value::BigInt(10),
            Value::Null,
        ]),
        Row::new(alloc::vec![
            Value::BigInt(2200),
            Value::text("public"),
            owner("public"),
            acl("public"),
        ]),
        Row::new(alloc::vec![
            Value::BigInt(spg_sql::catalog_registry::INFORMATION_SCHEMA_OID),
            Value::text("information_schema"),
            owner("information_schema"),
            acl("information_schema"),
        ]),
        // v7.39 (round 661) — F34. SPG answers 44 functions PG18 does not
        // have: the MySQL-dialect family, four `spg_*` of its own, the
        // extension families (uuid-ossp, pg_trgm, pg_prewarm) and fifteen
        // `pg_*` names PG never had — `pg_start_backup`, which PG15 removed.
        // (9.2.0 dropped the 55 `pg_stat_get_*` names PG never had.)
        // Every one of them is callable, so removing the
        // rows would cost discoverability; leaving them at
        // `pronamespace = 11` claims PostgreSQL provides them, which is the
        // same lie round 653 refused when it kept 149 dialect names OUT of
        // pg_proc. PG's own answer for functions core does not have is a
        // different namespace — that is where extension functions live —
        // so that is what these get.
        Row::new(alloc::vec![
            Value::BigInt(13500),
            Value::text("pg_spg"),
            Value::BigInt(10),
            Value::Null,
        ]),
    ];
    // 9.0.0 (C9) — every schema `CREATE SCHEMA` made. The registry has
    // held these names since v7.17.0 and nothing published them, so a
    // client asking whether its schema exists was told no while
    // `CREATE SCHEMA … IF NOT EXISTS` said it already did.
    for name in &cat.user_schemas() {
        let Some(oid) = user_schema_oid(cat, name) else {
            continue;
        };
        rows.push(Row::new(alloc::vec![
            Value::BigInt(oid),
            Value::text(name.clone()),
            owner(name),
            acl(name),
        ]));
    }
    // each with its toast namespace, owned by the role that first made it
    for sid in temp_ns {
        let owner = Value::BigInt(
            dir.owner_oid(
                cat.temp_slots()
                    .get(&sid)
                    .map(alloc::string::String::as_str),
            ),
        );
        for (base, prefix) in [
            (TEMP_NS_OID_BASE, "pg_temp"),
            (TEMP_TOAST_NS_OID_BASE, "pg_toast_temp"),
        ] {
            rows.push(Row::new(alloc::vec![
                Value::BigInt(base + i64::from(sid)),
                Value::text(alloc::format!("{prefix}_{sid}")),
                owner.clone(),
                Value::Null,
            ]));
        }
    }
    (schema, rows)
}

/// `pg_init_privs`: the ACLs `pg_catalog`, `public`, the catalog's own
/// relations and the built-in functions PUBLIC may not execute start with,
/// which pg_dump diffs each ACL against; one missing is written into every
/// dump as a GRANT or REVOKE.
pub(crate) fn synth_pg_init_privs(
    cat: &Catalog,
    dir: &crate::role_directory::RoleDirectory,
) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    let (schema, _) = crate::system_catalog::synth_empty_pg_catalog("__spg_pg_init_privs")
        .expect("pg_init_privs has a shape");
    let initial = |oid: i64, name: &str| {
        let owner = crate::schema_acl::schema_owner(cat, name).unwrap_or(dir.owner_name(None));
        let acl = alloc::format!("{{{owner}=UC/{owner},=U/{owner}}}");
        Row::new(alloc::vec![
            Value::BigInt(oid),
            Value::BigInt(2615),
            Value::Int(0),
            Value::Char1(b'i'),
            Value::text(acl),
        ])
    };
    let owner = dir.owner_name(None);
    let relations = crate::system_catalog::initial_relation_acls(cat, owner)
        .into_iter()
        .map(|(oid, acl)| {
            Row::new(alloc::vec![
                Value::BigInt(oid),
                Value::BigInt(1259),
                Value::Int(0),
                Value::Char1(b'i'),
                Value::text(acl),
            ])
        });
    let functions = crate::acl::builtin_functions::initial_function_acls(owner)
        .into_iter()
        .map(|(oid, acl)| {
            Row::new(alloc::vec![
                Value::BigInt(oid),
                Value::BigInt(1255),
                Value::Int(0),
                Value::Char1(b'i'),
                Value::text(acl),
            ])
        });
    let mut rows = alloc::vec![initial(11, "pg_catalog"), initial(2200, "public")];
    rows.extend(relations);
    rows.extend(functions);
    (schema, rows)
}

/// `pg_namespace` or `pg_init_privs`, by its staged name.
pub(crate) fn synth(engine: &crate::Engine, view: &str) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    let (cat, dir) = (
        engine.active_catalog(),
        crate::role_directory::RoleDirectory::of(engine),
    );
    if view == "__spg_pg_namespace" {
        synth_pg_namespace(cat, &dir)
    } else {
        synth_pg_init_privs(cat, &dir)
    }
}

/// `pg_my_temp_schema()`: the oid of this session's `pg_temp_N`, or 0
/// while it holds no temporary relation (as PostgreSQL has none yet).
pub(crate) fn my_temp_schema_oid(cat: &spg_storage::Catalog) -> i64 {
    let Some(prefix) = cat.temp_name_for("") else {
        return 0;
    };
    let held = cat.iter_tables().any(|t| {
        spg_sql::namespace::split_key(&t.schema().name)
            .1
            .starts_with(&prefix)
    });
    match crate::Engine::temp_session_of(&prefix) {
        Some(sid) if held => crate::system_catalog::TEMP_NS_OID_BASE + i64::from(sid),
        _ => 0,
    }
}
