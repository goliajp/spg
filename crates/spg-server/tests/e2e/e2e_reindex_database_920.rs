//! 9.2.0 — `REINDEX DATABASE` builds every index of the current database
//! again, and `REINDEX DATABASE` / `REINDEX SYSTEM` make PostgreSQL's
//! checks first.
//!
//! Both forms answered REINDEX and did nothing, so a database an older
//! release left with index keys under a replaced collation stayed wrong
//! after a whole-database REINDEX. Expected values are PostgreSQL 18.6's
//! for the same statements.

use crate::e2e_table_locks_920::{connect, err_detail, ok, spawn, unique_dir};
use std::net::TcpStream;

fn rows(s: &mut TcpStream, sql: &str) -> String {
    ok(s, sql).join(",")
}

/// The 9.1.0 data directories `e2e_alter_collation_rekey_920` describes:
/// `t1`, `t2` (primary key), `t3` with index keys under the collation an
/// ALTER replaced. One `REINDEX DATABASE` repairs all three.
#[test]
fn reindex_database_repairs_every_table_an_older_release_left() {
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/alter-collation-rekey");
    let counts = "SELECT (SELECT count(*) FROM t1 WHERE a = 'a'), \
                  (SELECT count(*) FROM t2 WHERE a = 'a'), \
                  (SELECT count(*) FROM t3 WHERE a = 'a')";
    for case in ["910-ckpt", "910-wal"] {
        let dir = unique_dir();
        crate::e2e_comments_920::copy_dir(&fixtures.join(case), &dir);
        let (mut child, addr) = spawn(&dir);
        let mut s = connect(&addr);
        ok(&mut s, "SET enable_seqscan = off");
        eprintln!("{case} as opened: {}", rows(&mut s, counts));
        ok(&mut s, "REINDEX DATABASE");
        assert_eq!(rows(&mut s, counts), "1|1|1", "{case}");
        child.kill().unwrap();
        child.wait().unwrap();
        let (mut child, addr) = spawn(&dir);
        let mut s = connect(&addr);
        ok(&mut s, "SET enable_seqscan = off");
        assert_eq!(rows(&mut s, counts), "1|1|1", "{case} replayed");
        for t in ["t1", "t2", "t3"] {
            let sql = format!("SELECT a FROM {t} ORDER BY a");
            assert_eq!(rows(&mut s, &sql), "B,a", "{case}: {sql}");
        }
        let sql = "INSERT INTO t2 VALUES ('a')";
        let want = "23505 duplicate key value violates unique constraint \"t2_pkey\"";
        assert_eq!(err_detail(&mut s, sql).0, want, "{case}");
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

#[test]
fn reindex_database_and_system_make_postgresqls_checks() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    let db = rows(&mut s, "SELECT current_database()");
    ok(&mut s, "CREATE TABLE u (a int PRIMARY KEY, b text UNIQUE)");
    ok(&mut s, "INSERT INTO u VALUES (1, 'x'), (2, 'y')");
    // the database's name is not an index name, even with an index of that
    // name off the search path
    ok(&mut s, "CREATE SCHEMA hidden");
    ok(&mut s, "CREATE TABLE hidden.h (a int)");
    ok(&mut s, &format!("CREATE INDEX \"{db}\" ON hidden.h (a)"));
    for sql in [
        "REINDEX DATABASE".to_string(),
        format!("REINDEX DATABASE {db}"),
        "REINDEX SYSTEM".to_string(),
        format!("REINDEX SYSTEM {db}"),
        "REINDEX DATABASE CONCURRENTLY".to_string(),
        "REINDEX (VERBOSE) DATABASE".to_string(),
    ] {
        ok(&mut s, &sql);
    }
    let other = "0A000 can only reindex the currently open database";
    let refused = [
        ("REINDEX DATABASE nosuchdb", other),
        ("REINDEX DATABASE template1", other),
        ("REINDEX SYSTEM nosuchdb", other),
        (
            "REINDEX SYSTEM CONCURRENTLY",
            "0A000 cannot reindex system catalogs concurrently",
        ),
        (
            "REINDEX SYSTEM CONCURRENTLY nosuchdb",
            "0A000 cannot reindex system catalogs concurrently",
        ),
        (
            "DO $$ BEGIN REINDEX DATABASE; END $$",
            "25001 REINDEX DATABASE cannot be executed from a function",
        ),
    ];
    for (sql, want) in refused {
        assert_eq!(err_detail(&mut s, sql).0, want, "{sql}");
    }
    // a database is named by one identifier, compared as written
    let sql = format!("REINDEX DATABASE public.{db}");
    let want = "42601 syntax error at or near \".\"";
    assert_eq!(err_detail(&mut s, &sql).0, want, "{sql}");
    let sql = format!("REINDEX DATABASE \"{}\"", db.to_uppercase());
    assert_eq!(err_detail(&mut s, &sql).0, other, "{sql}");
    ok(&mut s, &format!("REINDEX SYSTEM {}", db.to_uppercase()));
    for (sql, want) in [
        ("REINDEX DATABASE", "REINDEX DATABASE"),
        ("REINDEX SYSTEM", "REINDEX SYSTEM"),
        ("REINDEX SCHEMA public", "REINDEX SCHEMA"),
        ("REINDEX SYSTEM CONCURRENTLY", "REINDEX CONCURRENTLY"),
    ] {
        ok(&mut s, "BEGIN");
        let want = format!("25001 {want} cannot run inside a transaction block");
        assert_eq!(err_detail(&mut s, sql).0, want, "{sql}");
        ok(&mut s, "ROLLBACK");
    }
    ok(&mut s, "BEGIN");
    ok(&mut s, "REINDEX TABLE u");
    ok(&mut s, "ROLLBACK");
    // the database's owner, or a member of pg_maintain
    ok(&mut s, "CREATE ROLE r1 LOGIN");
    ok(&mut s, "CREATE ROLE r2 LOGIN");
    ok(&mut s, "GRANT pg_maintain TO r2");
    ok(&mut s, "SET ROLE r1");
    let owner = format!("42501 must be owner of database {db}");
    for sql in ["REINDEX DATABASE", "REINDEX SYSTEM"] {
        assert_eq!(err_detail(&mut s, sql).0, owner, "{sql}");
    }
    assert_eq!(err_detail(&mut s, "REINDEX DATABASE nosuchdb").0, other);
    ok(&mut s, "SET ROLE r2");
    ok(&mut s, "REINDEX DATABASE");
    ok(&mut s, "REINDEX SYSTEM");
    ok(&mut s, "RESET ROLE");
    ok(&mut s, "SET enable_seqscan = off");
    assert_eq!(rows(&mut s, "SELECT b FROM u WHERE a = 2"), "y");
    assert_eq!(rows(&mut s, "SELECT a FROM u WHERE b = 'x'"), "1");
    child.kill().unwrap();
    child.wait().unwrap();
}
