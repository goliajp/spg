//! 9.2.0 — a schema has an owner and an ACL, as on PostgreSQL 18.6.
//!
//! `CREATE SCHEMA … AUTHORIZATION r` was parsed and the role dropped, so
//! every schema showed the bootstrap role as owner and a pg_dump of it
//! restored under whoever ran the restore. `GRANT … ON SCHEMA s` was refused
//! for any schema but the three built-in ones, `ALTER SCHEMA … OWNER TO` and
//! `… RENAME TO` reported success and did nothing, and `has_schema_privilege`
//! answered about `public` whatever schema it was asked about. Values
//! measured against PG 18.6.

use spg_engine::{Engine, QueryResult};

fn ok(e: &mut Engine, sql: &str) {
    e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x:?}"));
}

fn err(e: &mut Engine, sql: &str) -> String {
    let err = e.execute(sql).expect_err(sql);
    let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
    let msg = msg
        .strip_prefix("eval: type mismatch: ")
        .or_else(|| msg.strip_prefix("unsupported: "))
        .unwrap_or(&msg);
    format!("{code} {msg}")
}

fn col(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x:?}")) {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| {
                r.values
                    .iter()
                    .map(spg_engine::eval::value_to_text)
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect::<Vec<_>>()
            .join(","),
        other => panic!("{sql}: {other:?}"),
    }
}

fn seeded() -> Engine {
    let mut e = Engine::new();
    ok(&mut e, "CREATE ROLE bob");
    ok(&mut e, "CREATE ROLE carol");
    e
}

fn nsp(e: &mut Engine, schema: &str) -> String {
    col(
        e,
        &format!(
            "SELECT pg_get_userbyid(nspowner), nspacl FROM pg_namespace WHERE nspname = '{schema}'"
        ),
    )
}

#[test]
fn authorization_names_the_owner() {
    let mut e = seeded();
    ok(&mut e, "CREATE SCHEMA s2 AUTHORIZATION bob");
    ok(&mut e, "CREATE SCHEMA AUTHORIZATION carol");
    assert_eq!(nsp(&mut e, "s2"), "bob|NULL");
    assert_eq!(nsp(&mut e, "carol"), "carol|NULL");
    assert_eq!(
        err(&mut e, "CREATE SCHEMA AUTHORIZATION nosuch"),
        "42704 role \"nosuch\" does not exist"
    );
    // An existing schema keeps its owner.
    ok(&mut e, "CREATE SCHEMA IF NOT EXISTS s2 AUTHORIZATION carol");
    assert_eq!(nsp(&mut e, "s2"), "bob|NULL");
}

#[test]
fn the_first_grant_or_revoke_writes_the_default_out() {
    let mut e = seeded();
    ok(&mut e, "CREATE SCHEMA s1 AUTHORIZATION bob");
    ok(&mut e, "REVOKE USAGE ON SCHEMA s1 FROM carol");
    assert_eq!(nsp(&mut e, "s1"), "bob|{bob=UC/bob}");
    ok(
        &mut e,
        "GRANT USAGE ON SCHEMA s1 TO carol WITH GRANT OPTION",
    );
    assert_eq!(nsp(&mut e, "s1"), "bob|{bob=UC/bob,carol=U*/bob}");
    assert_eq!(
        col(
            &mut e,
            "SELECT has_schema_privilege('carol', 's1', 'USAGE'), \
             has_schema_privilege('carol', 's1', 'CREATE'), \
             has_schema_privilege('carol', 's1', 'CREATE, USAGE')"
        ),
        "true|false|true"
    );
    // The owner holds only what the list says.
    ok(&mut e, "REVOKE ALL ON SCHEMA s1 FROM bob");
    assert_eq!(nsp(&mut e, "s1"), "bob|{carol=U*/bob}");
    assert_eq!(
        col(&mut e, "SELECT has_schema_privilege('bob', 's1', 'USAGE')"),
        "false"
    );
    // A superuser holds everything.
    assert_eq!(
        col(&mut e, "SELECT has_schema_privilege('s1', 'CREATE')"),
        "true"
    );
    // Everything revoked is an empty list, not the default: `{}`, and the
    // next grant starts from it (pg_dump writes exactly this pair).
    ok(&mut e, "CREATE SCHEMA s3 AUTHORIZATION bob");
    ok(&mut e, "REVOKE ALL ON SCHEMA s3 FROM bob");
    assert_eq!(nsp(&mut e, "s3"), "bob|{}");
    ok(&mut e, "GRANT USAGE ON SCHEMA s3 TO bob");
    assert_eq!(nsp(&mut e, "s3"), "bob|{bob=U/bob}");
    ok(
        &mut e,
        "REVOKE ALL ON SCHEMA public FROM pg_database_owner, PUBLIC",
    );
    assert_eq!(nsp(&mut e, "public"), "pg_database_owner|{}");
}

#[test]
fn has_schema_privilege_asks_about_the_schema_it_names() {
    let mut e = seeded();
    ok(&mut e, "CREATE SCHEMA s1");
    assert_eq!(
        col(
            &mut e,
            "SELECT has_schema_privilege('carol', 's1', 'USAGE'), \
             has_schema_privilege('carol', 'pg_catalog', 'USAGE'), \
             has_schema_privilege('carol', 'information_schema', 'CREATE')"
        ),
        "false|true|false"
    );
    assert_eq!(
        err(&mut e, "SELECT has_schema_privilege('nosuch', 'USAGE')"),
        "3F000 schema \"nosuch\" does not exist"
    );
    assert_eq!(
        err(&mut e, "SELECT has_schema_privilege('s1', 'SELECT')"),
        "22023 unrecognized privilege type: \"SELECT\""
    );
    assert_eq!(
        err(&mut e, "GRANT SELECT ON SCHEMA s1 TO bob"),
        "0LP01 invalid privilege type SELECT for schema"
    );
    assert_eq!(
        err(&mut e, "GRANT USAGE ON SCHEMA nosuch TO bob"),
        "3F000 schema \"nosuch\" does not exist"
    );
}

#[test]
fn a_new_owner_takes_the_old_ones_place_in_the_list() {
    let mut e = seeded();
    ok(&mut e, "CREATE SCHEMA s2 AUTHORIZATION bob");
    ok(&mut e, "GRANT USAGE ON SCHEMA s2 TO carol");
    ok(&mut e, "REVOKE ALL ON SCHEMA s2 FROM bob");
    ok(&mut e, "ALTER SCHEMA s2 OWNER TO carol");
    assert_eq!(nsp(&mut e, "s2"), "carol|{carol=U/carol}");
    // The old owner's own entry becomes the new owner's, merged with any
    // the new owner already had.
    ok(&mut e, "CREATE ROLE dave");
    ok(&mut e, "CREATE SCHEMA s4 AUTHORIZATION bob");
    ok(&mut e, "GRANT USAGE ON SCHEMA s4 TO carol");
    ok(&mut e, "GRANT CREATE ON SCHEMA s4 TO dave");
    ok(&mut e, "ALTER SCHEMA s4 OWNER TO carol");
    assert_eq!(nsp(&mut e, "s4"), "carol|{carol=UC/carol,dave=C/carol}");
    ok(&mut e, "ALTER SCHEMA s4 OWNER TO dave");
    assert_eq!(nsp(&mut e, "s4"), "dave|{dave=UC/dave}");
    ok(&mut e, "ALTER SCHEMA public OWNER TO bob");
    assert_eq!(nsp(&mut e, "public"), "bob|{bob=UC/bob,=U/bob}");
    assert_eq!(
        err(&mut e, "ALTER SCHEMA nosuch OWNER TO bob"),
        "3F000 schema \"nosuch\" does not exist"
    );
    assert_eq!(
        err(&mut e, "ALTER SCHEMA s2 OWNER TO nosuch"),
        "42704 role \"nosuch\" does not exist"
    );
}

#[test]
fn a_grant_on_a_built_in_schema_lands_on_that_schema() {
    let mut e = seeded();
    assert_eq!(
        col(
            &mut e,
            "SELECT nspowner FROM pg_namespace WHERE nspname IN ('public', 'pg_catalog') ORDER BY 1"
        ),
        "10,6171"
    );
    ok(&mut e, "GRANT USAGE ON SCHEMA pg_catalog TO carol");
    assert_eq!(
        col(
            &mut e,
            "SELECT nspname, nspacl FROM pg_namespace \
             WHERE nspname IN ('public', 'pg_catalog', 'information_schema') ORDER BY 1"
        ),
        "information_schema|{postgres=UC/postgres,=U/postgres},\
         pg_catalog|{postgres=UC/postgres,=U/postgres,carol=U/postgres},\
         public|{pg_database_owner=UC/pg_database_owner,=U/pg_database_owner}"
    );
}

#[test]
fn rename_carries_the_owner_and_the_list() {
    let mut e = seeded();
    ok(&mut e, "CREATE SCHEMA s1 AUTHORIZATION bob");
    ok(&mut e, "GRANT USAGE ON SCHEMA s1 TO carol");
    ok(&mut e, "CREATE SCHEMA s2");
    ok(&mut e, "ALTER SCHEMA s1 RENAME TO s1r");
    assert_eq!(nsp(&mut e, "s1r"), "bob|{bob=UC/bob,carol=U/bob}");
    assert_eq!(nsp(&mut e, "s1"), "");
    assert_eq!(
        err(&mut e, "ALTER SCHEMA s1r RENAME TO pg_x"),
        "42939 unacceptable schema name \"pg_x\"\nDETAIL:  The prefix \"pg_\" is reserved for system schemas."
    );
    assert_eq!(
        err(&mut e, "ALTER SCHEMA s1r RENAME TO s2"),
        "42P06 schema \"s2\" already exists"
    );
    assert_eq!(
        err(&mut e, "ALTER SCHEMA nosuch RENAME TO s9"),
        "3F000 schema \"nosuch\" does not exist"
    );
    // Dropped with its schema: a new one of the same name starts clean.
    ok(&mut e, "DROP SCHEMA s1r");
    ok(&mut e, "CREATE SCHEMA s1r");
    assert_eq!(nsp(&mut e, "s1r"), "admin|NULL");
}

#[test]
fn owners_and_lists_survive_a_restart() {
    let mut e = seeded();
    ok(&mut e, "CREATE SCHEMA s1 AUTHORIZATION bob");
    ok(&mut e, "GRANT USAGE ON SCHEMA s1 TO carol");
    ok(&mut e, "GRANT CREATE ON SCHEMA public TO carol");
    ok(&mut e, "CREATE SCHEMA s3");
    ok(&mut e, "REVOKE ALL ON SCHEMA s3 FROM CURRENT_USER");
    let restored = spg_storage::Catalog::deserialize(&e.catalog().serialize()).expect("round-trip");
    assert_eq!(restored.schema_owner("s1"), Some("bob"));
    assert_eq!(
        restored.schema_acl_of("s1"),
        e.catalog().schema_acl_of("s1")
    );
    assert_eq!(
        restored.schema_acl_of("public"),
        e.catalog().schema_acl_of("public")
    );
    assert_eq!(restored.schema_acl_of("s1").map(<[_]>::len), Some(2));
    assert_eq!(restored.schema_acl_of("s3"), Some(&[][..]));
    assert_eq!(restored.schema_acl_of("s4"), None);
}

#[test]
fn grants_and_owners_follow_commit_and_rollback() {
    let mut e = seeded();
    ok(&mut e, "CREATE SCHEMA s1 AUTHORIZATION bob");
    ok(&mut e, "BEGIN");
    ok(&mut e, "GRANT USAGE ON SCHEMA s1 TO carol");
    ok(&mut e, "ALTER SCHEMA s1 OWNER TO carol");
    ok(&mut e, "COMMIT");
    assert_eq!(nsp(&mut e, "s1"), "carol|{carol=UC/carol}");
    ok(&mut e, "BEGIN");
    ok(&mut e, "GRANT CREATE ON SCHEMA s1 TO bob");
    ok(&mut e, "ROLLBACK");
    assert_eq!(nsp(&mut e, "s1"), "carol|{carol=UC/carol}");
}

#[test]
fn only_an_owner_gives_a_schema_away() {
    let mut e = seeded();
    ok(&mut e, "CREATE ROLE alice");
    // Making a schema at all takes the database's CREATE.
    ok(&mut e, "GRANT CREATE ON DATABASE spg TO alice");
    ok(&mut e, "CREATE SCHEMA a1 AUTHORIZATION alice");
    ok(&mut e, "CREATE SCHEMA b1 AUTHORIZATION bob");
    ok(&mut e, "SET ROLE alice");
    assert_eq!(
        err(&mut e, "CREATE SCHEMA a2 AUTHORIZATION bob"),
        "42501 must be able to SET ROLE \"bob\""
    );
    assert_eq!(
        err(&mut e, "ALTER SCHEMA a1 OWNER TO bob"),
        "42501 must be able to SET ROLE \"bob\""
    );
    assert_eq!(
        err(&mut e, "ALTER SCHEMA public OWNER TO alice"),
        "42501 must be owner of schema public"
    );
    assert_eq!(
        err(&mut e, "ALTER SCHEMA b1 RENAME TO b2"),
        "42501 must be owner of schema b1"
    );
    assert_eq!(
        err(&mut e, "GRANT USAGE ON SCHEMA b1 TO alice"),
        "42501 permission denied for schema b1"
    );
    // PUBLIC's USAGE is something to hold, not something to pass on.
    ok(&mut e, "GRANT CREATE ON SCHEMA public TO alice");
    ok(&mut e, "GRANT USAGE ON SCHEMA a1 TO bob");
    ok(&mut e, "RESET ROLE");
    assert_eq!(
        col(
            &mut e,
            "SELECT has_schema_privilege('alice', 'public', 'CREATE')"
        ),
        "false"
    );
    assert_eq!(
        nsp(&mut e, "public"),
        "pg_database_owner|{pg_database_owner=UC/pg_database_owner,=U/pg_database_owner}"
    );
    assert_eq!(nsp(&mut e, "a1"), "alice|{alice=UC/alice,bob=U/alice}");
    // A grant option is passed on under the holder's own name.
    ok(
        &mut e,
        "GRANT USAGE ON SCHEMA b1 TO alice WITH GRANT OPTION",
    );
    ok(&mut e, "SET ROLE alice");
    ok(&mut e, "GRANT USAGE, CREATE ON SCHEMA b1 TO carol");
    ok(&mut e, "RESET ROLE");
    assert_eq!(
        nsp(&mut e, "b1"),
        "bob|{bob=UC/bob,alice=U*/bob,carol=U/alice}"
    );
}

#[test]
fn pg_init_privs_holds_what_the_built_in_schemas_start_with() {
    let mut e = seeded();
    // pg_dump diffs a schema's ACL against this; without the rows every
    // dump carried `GRANT USAGE ON SCHEMA pg_catalog TO PUBLIC`.
    assert_eq!(
        col(
            &mut e,
            "SELECT objoid::regnamespace::text, classoid, objsubid, privtype, initprivs \
             FROM pg_init_privs WHERE classoid = 'pg_namespace'::regclass ORDER BY objoid"
        ),
        "pg_catalog|2615|0|i|{postgres=UC/postgres,=U/postgres},\
         public|2615|0|i|{pg_database_owner=UC/pg_database_owner,=U/pg_database_owner}"
    );
}
