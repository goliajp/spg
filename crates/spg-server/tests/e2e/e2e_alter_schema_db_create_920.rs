//! 9.2.0 — renaming a schema or giving it away needs CREATE on the
//! database, as on PostgreSQL, besides owning the schema.
//!
//! A schema's owner without the database's CREATE renamed it and gave it
//! to a role it belonged to. Expected values are PostgreSQL 18.6's for the
//! same statements, run by a role that logged in with its password.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_scram_client::scram_login;
use crate::e2e_table_locks_920::{ok, unique_dir};

const SCHEMAS: &str = "SELECT nspname || '|' || pg_get_userbyid(nspowner) FROM pg_namespace \
                       WHERE nspname LIKE 'sd%' ORDER BY 1";

#[test]
fn a_schema_owner_needs_the_databases_create_to_rename_or_give_it_away() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE sdr LOGIN PASSWORD 'pw'",
        "CREATE ROLE sdg NOLOGIN",
        "CREATE ROLE sdo LOGIN PASSWORD 'pw'",
        "GRANT sdg TO sdr",
        "CREATE SCHEMA sd1 AUTHORIZATION sdr",
        "CREATE SCHEMA sd2 AUTHORIZATION sdr",
        "CREATE SCHEMA sd3 AUTHORIZATION sdr",
    ] {
        ok(&mut s, sql);
    }
    let db = one(&mut s, "SELECT current_database()");
    let denied = format!("42501 permission denied for database {db}");
    let addr = std::fs::read_to_string(dir.join("addr")).unwrap();
    let mut r = scram_login(&addr, "sdr", "pw");
    for (sql, want) in [
        ("ALTER SCHEMA sd1 RENAME TO sd1x", denied.as_str()),
        ("ALTER SCHEMA sd2 OWNER TO sdg", denied.as_str()),
        // the database is asked before the reserved prefix
        ("ALTER SCHEMA sd1 RENAME TO pg_sd", denied.as_str()),
        (
            "ALTER SCHEMA sd2 OWNER TO sdo",
            "42501 must be able to SET ROLE \"sdo\"",
        ),
        (
            "ALTER SCHEMA sd1 RENAME TO sd2",
            "42P06 schema \"sd2\" already exists",
        ),
    ] {
        assert_eq!(err(&mut r, sql), want, "{sql}");
    }
    // giving the schema to its own owner changes nothing and asks nothing
    ok(&mut r, "ALTER SCHEMA sd2 OWNER TO sdr");
    assert_eq!(ok(&mut s, SCHEMAS), ["sd1|sdr", "sd2|sdr", "sd3|sdr"]);
    // CREATE held through a role the owner belongs to counts too
    ok(&mut s, &format!("GRANT CREATE ON DATABASE \"{db}\" TO sdg"));
    ok(&mut r, "ALTER SCHEMA sd1 RENAME TO sd1x");
    ok(&mut r, "ALTER SCHEMA sd2 OWNER TO sdg");
    ok(
        &mut s,
        &format!("REVOKE CREATE ON DATABASE \"{db}\" FROM sdg"),
    );
    // the owner through membership, still without the database's CREATE
    assert_eq!(err(&mut r, "ALTER SCHEMA sd2 RENAME TO sd2x"), denied);
    assert_eq!(err(&mut r, "ALTER SCHEMA sd2 OWNER TO sdr"), denied);
    // a superuser is not asked
    ok(&mut s, "ALTER SCHEMA sd3 RENAME TO sd3x");
    assert_eq!(ok(&mut s, SCHEMAS), ["sd1x|sdr", "sd2|sdg", "sd3x|sdr"]);
    child.kill().unwrap();
    child.wait().unwrap();
}
