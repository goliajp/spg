//! 9.2.0 — `ALTER DATABASE d RENAME TO d2` renames the database, and its
//! tables, sequences and views go with it, as on PostgreSQL.
//!
//! The statement reported success and did nothing: the database kept its
//! name, and every refusal PostgreSQL makes (the current database, a
//! name in use, a missing database, another session on it, a role that
//! does not own it or lacks CREATEDB) was a success too. Expected values
//! are PostgreSQL 18.6's for the same statements.

use std::io::Write;

use crate::e2e_database_listing_900::open;
use crate::e2e_drop_column_920::{across_restarts, err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

fn addr(dir: &std::path::Path) -> String {
    std::fs::read_to_string(dir.join("addr")).unwrap()
}

/// Close a session the way a client does, so the server stops counting it.
fn terminate(mut s: std::net::TcpStream) {
    s.write_all(&[b'X', 0, 0, 0, 4]).unwrap();
}

#[test]
fn a_renamed_database_takes_its_relations_along() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE rr",
        "CREATE DATABASE rd1",
        "ALTER DATABASE rd1 OWNER TO rr",
        "ALTER ROLE rr IN DATABASE rd1 SET work_mem = '7MB'",
    ] {
        ok(&mut s, sql);
    }
    let mut d = open(&addr(&dir), "rd1");
    for sql in [
        "CREATE TABLE t (a int)",
        "INSERT INTO t VALUES (1)",
        "CREATE SCHEMA s",
        "CREATE TABLE s.u (b int)",
        "INSERT INTO s.u VALUES (2)",
        "CREATE SEQUENCE q",
        "CREATE VIEW v AS SELECT a FROM t",
    ] {
        ok(&mut d, sql);
    }
    assert_eq!(
        err(&mut d, "ALTER DATABASE rd1 RENAME TO rd2"),
        "0A000 current database cannot be renamed"
    );
    assert_eq!(
        err(&mut s, "ALTER DATABASE rd1 RENAME TO rd2"),
        "55006 database \"rd1\" is being accessed by other users"
    );
    terminate(d);
    ok(&mut s, "CREATE DATABASE rd3");
    for (sql, want) in [
        (
            "ALTER DATABASE rd1 RENAME TO rd3",
            "42P04 database \"rd3\" already exists",
        ),
        (
            "ALTER DATABASE nosuch RENAME TO rd4",
            "3D000 database \"nosuch\" does not exist",
        ),
        (
            "ALTER ROLE rr IN DATABASE nosuch SET work_mem = '1MB'",
            "3D000 database \"nosuch\" does not exist",
        ),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    // the closed session may take a moment to leave the server's list
    let mut renamed = false;
    for _ in 0..50 {
        if crate::e2e_table_locks_920::q(&mut s, "ALTER DATABASE rd1 RENAME TO rd2").is_ok() {
            renamed = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(renamed, "the rename never got past the closed session");
    assert_eq!(
        ok(
            &mut s,
            "SELECT datname FROM pg_database WHERE datname LIKE 'rd%' ORDER BY 1"
        ),
        ["rd2", "rd3"]
    );
    let check = |s: &mut std::net::TcpStream| {
        assert_eq!(
            ok(
                s,
                "SELECT datname, pg_get_userbyid(datdba) FROM pg_database WHERE datname = 'rd2'"
            ),
            ["rd2|rr"]
        );
        assert_eq!(
            ok(
                s,
                "SELECT d.datname, s.setconfig FROM pg_db_role_setting s \
                 JOIN pg_database d ON d.oid = s.setdatabase WHERE d.datname LIKE 'rd%'"
            ),
            ["rd2|{work_mem=7MB}"]
        );
        let mut d = open(&addr(&dir), "rd2");
        assert_eq!(one(&mut d, "SELECT current_database()"), "rd2");
        assert_eq!(one(&mut d, "SELECT a FROM t"), "1");
        assert_eq!(one(&mut d, "SELECT b FROM s.u"), "2");
        assert_eq!(
            one(&mut d, "SELECT count(*) FROM pg_class WHERE relname = 'q'"),
            "1"
        );
        assert_eq!(one(&mut d, "SELECT a FROM v"), "1");
        terminate(d);
    };
    let mut child = across_restarts(&dir, child, check);
    child.kill().unwrap();
    child.wait().unwrap();
}

/// Only the owner may rename a database, and only while it holds CREATEDB.
#[test]
fn a_database_is_renamed_by_its_owner_with_createdb() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE ru",
        "CREATE ROLE rc CREATEDB",
        "CREATE DATABASE pa1",
        "CREATE DATABASE pa2",
        "ALTER DATABASE pa2 OWNER TO ru",
        "SET ROLE ru",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err(&mut s, "ALTER DATABASE pa1 RENAME TO pa9"),
        "42501 must be owner of database pa1"
    );
    assert_eq!(
        err(&mut s, "ALTER DATABASE pa2 RENAME TO pa9"),
        "42501 permission denied to rename database"
    );
    for sql in [
        "RESET ROLE",
        "ALTER DATABASE pa2 OWNER TO rc",
        "SET ROLE rc",
    ] {
        ok(&mut s, sql);
    }
    ok(&mut s, "ALTER DATABASE pa2 RENAME TO pa9");
    ok(&mut s, "RESET ROLE");
    assert_eq!(
        ok(
            &mut s,
            "SELECT datname FROM pg_database WHERE datname LIKE 'pa%' ORDER BY 1"
        ),
        ["pa1", "pa9"]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
