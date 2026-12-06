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

#[test]
fn reindex_verbose_reports_the_rebuilt_user_indexes() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    for sql in [
        "CREATE TABLE t (id int PRIMARY KEY, v int)",
        "CREATE INDEX t_v ON t (v)",
        "INSERT INTO t VALUES (2,20), (1,10)",
        "CREATE TABLE empty_no_index (v int)",
        "CREATE SCHEMA other",
        "CREATE TABLE other.u (v int)",
        "CREATE INDEX t_v ON other.u (v)",
        "SET client_min_messages = warning",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        reindex_notices(&mut s, "REINDEX (VERBOSE) INDEX other.t_v"),
        ["INFO 00000 index \"t_v\" was reindexed"]
    );
    assert_eq!(
        reindex_notices(&mut s, "REINDEX (VERBOSE) INDEX t_pkey"),
        ["INFO 00000 index \"t_pkey\" was reindexed"]
    );
    assert_eq!(
        reindex_notices(&mut s, "REINDEX (VERBOSE) TABLE t"),
        [
            "INFO 00000 index \"t_pkey\" was reindexed",
            "INFO 00000 index \"t_v\" was reindexed",
        ]
    );
    assert_eq!(
        reindex_notices(&mut s, "REINDEX (VERBOSE) DATABASE"),
        [
            "INFO 00000 index \"t_pkey\" was reindexed",
            "INFO 00000 index \"t_v\" was reindexed",
            "INFO 00000 table \"public.t\" was reindexed",
            "INFO 00000 index \"t_v\" was reindexed",
            "INFO 00000 table \"other.u\" was reindexed",
        ]
    );
    assert_eq!(
        reindex_notices(&mut s, "REINDEX (VERBOSE FALSE) DATABASE"),
        Vec::<String>::new()
    );
    ok(&mut s, "SET client_min_messages = notice");
    assert_eq!(
        reindex_notices(&mut s, "REINDEX (VERBOSE) TABLE empty_no_index"),
        ["NOTICE 00000 table \"empty_no_index\" has no indexes to reindex"]
    );
    assert_eq!(rows(&mut s, "SELECT id,v FROM t ORDER BY id"), "1|10,2|20");
    child.kill().unwrap();
    child.wait().unwrap();
}

fn reindex_notices(s: &mut TcpStream, sql: &str) -> Vec<String> {
    use crate::e2e_table_locks_920::msg;
    use std::io::Write;

    let mut command = vec![b'Q'];
    command.extend_from_slice(&((sql.len() + 5) as u32).to_be_bytes());
    command.extend_from_slice(sql.as_bytes());
    command.push(0);
    s.write_all(&command).unwrap();

    let mut notices = Vec::new();
    let mut complete = false;
    loop {
        let (kind, body) = msg(s);
        match kind {
            b'N' => {
                let mut fields = body.split(|b| *b == 0);
                let mut get = |tag| {
                    let field = fields.find(|f| f.first() == Some(&tag)).unwrap();
                    String::from_utf8(field[1..].to_vec()).unwrap()
                };
                notices.push(format!("{} {} {}", get(b'S'), get(b'C'), get(b'M')));
            }
            b'C' => {
                assert_eq!(body, b"REINDEX\0", "{sql}");
                complete = true;
            }
            b'E' => panic!("{sql}: {:?}", String::from_utf8_lossy(&body)),
            b'Z' => {
                assert!(complete, "{sql}");
                return notices;
            }
            _ => {}
        }
    }
}
