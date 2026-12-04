//! 9.2.0 — `CREATE OR REPLACE VIEW` over someone else's view is refused,
//! as on PostgreSQL, and MySQL's `SQL SECURITY INVOKER` is kept.
//!
//! A role with CREATE on the schema replaced a view it did not own; the
//! view kept its owner and went on reading with the owner's privileges, so
//! the replacing role chose what the owner's rights were spent on. MySQL's
//! `SQL SECURITY INVOKER` parsed and was dropped, so such a view read with
//! its owner's privileges too. Expected values are PostgreSQL 18.6's and
//! MySQL 9.7.4's for the same statements, run by roles that logged in with
//! their passwords.

use std::net::TcpStream;

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_mysql_lock_tables_blocks_writer_920 as my_sql;
use crate::e2e_mysqlwire_caching_sha2 as my;
use crate::e2e_scram_client::scram_login;
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

const VIEWS: &str = "SELECT c.relname || '|' || pg_get_userbyid(c.relowner) || '|' || \
                     replace(pg_get_viewdef(c.oid), E'\\n', ' ') FROM pg_class c \
                     WHERE c.relname IN ('rv', 'rw', 'rg', 'rn') ORDER BY 1";

#[test]
fn only_the_owner_replaces_a_view() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE ro LOGIN PASSWORD 'pw'",
        "CREATE ROLE rr LOGIN PASSWORD 'pw'",
        "CREATE ROLE rgrp NOLOGIN",
        "GRANT rgrp TO rr",
        "CREATE TABLE rsecret (a int)",
        "INSERT INTO rsecret VALUES (42)",
        "ALTER TABLE rsecret OWNER TO ro",
        "GRANT CREATE ON SCHEMA public TO ro, rr",
        "CREATE SCHEMA rs AUTHORIZATION ro",
        "GRANT CREATE, USAGE ON SCHEMA rs TO rr",
    ] {
        ok(&mut s, sql);
    }
    let addr = std::fs::read_to_string(dir.join("addr")).unwrap();
    let mut o = scram_login(&addr, "ro", "pw");
    for sql in [
        "CREATE VIEW rv AS SELECT 1 AS a",
        "CREATE VIEW rs.rw AS SELECT 1 AS a",
        "CREATE VIEW rg AS SELECT 1 AS a",
    ] {
        ok(&mut o, sql);
    }
    ok(&mut s, "ALTER VIEW rg OWNER TO rgrp");
    let mut r = scram_login(&addr, "rr", "pw");
    for (sql, want) in [
        (
            "CREATE OR REPLACE VIEW rv AS SELECT a FROM rsecret",
            "42501 must be owner of view rv",
        ),
        // the column check comes after the owner's
        (
            "CREATE OR REPLACE VIEW rv AS SELECT 2 AS b",
            "42501 must be owner of view rv",
        ),
        (
            "CREATE OR REPLACE VIEW rs.rw AS SELECT a FROM rsecret",
            "42501 must be owner of view rw",
        ),
        (
            "CREATE OR REPLACE VIEW rsecret AS SELECT 1 AS a",
            "42501 must be owner of table rsecret",
        ),
    ] {
        assert_eq!(err(&mut r, sql), want, "{sql}");
    }
    // a view the role owns through a group, and one it made, it replaces
    ok(&mut r, "CREATE OR REPLACE VIEW rg AS SELECT 1 AS a, 3 AS c");
    ok(&mut r, "CREATE OR REPLACE VIEW rn AS SELECT 5 AS a");
    ok(&mut r, "CREATE OR REPLACE VIEW rn AS SELECT 5 AS a, 6 AS b");
    // a superuser is not asked
    ok(
        &mut s,
        "CREATE OR REPLACE VIEW rs.rw AS SELECT 1 AS a, 7 AS d",
    );
    assert_eq!(
        ok(&mut s, VIEWS),
        [
            "rg|rgrp| SELECT 1 AS a,     3 AS c;",
            "rn|rr| SELECT 5 AS a,     6 AS b;",
            "rv|ro| SELECT 1 AS a;",
            "rw|ro| SELECT 1 AS a,     7 AS d;",
        ]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A MySQL login checked with `mysql_native_password`.
fn mysql_login(addr: &str, user: &str, pw: &str) -> TcpStream {
    let mut s: TcpStream = crate::common::connect_to(addr);
    s.set_read_timeout(Some(std::time::Duration::from_secs(30)))
        .unwrap();
    let (_, greeting) = my::read_packet(&mut s);
    let scramble = my::extract_scramble(&greeting);
    let resp = my::mysql_native_response(&scramble, pw);
    let payload = my::build_handshake_response(user, &resp, "mysql_native_password");
    my::write_packet(&mut s, 1, &payload);
    let (_, p) = my::read_packet(&mut s);
    assert_eq!(p[0], 0x00, "login {user}: {}", String::from_utf8_lossy(&p));
    s
}

/// MySQL 9.7.4: `SQL SECURITY INVOKER` reads as the reader; `ALTER VIEW`
/// keeps the security it does not write, `CREATE OR REPLACE` goes back
/// to DEFINER.
#[test]
fn mysql_sql_security_invoker_reads_as_the_reader() {
    let dir = unique_dir();
    let (child, addrs) = crate::common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_pgwire()
        .with_mysqlwire()
        .spawn();
    let _child = crate::common::ChildGuard(child);
    let pg_addr = addrs.pgwire.unwrap();
    let mut s = connect(&pg_addr);
    for sql in [
        "CREATE ROLE msu SUPERUSER LOGIN PASSWORD 'pw'",
        "CREATE ROLE mrd LOGIN PASSWORD 'pw'",
        "CREATE TABLE msecret (a int)",
        "INSERT INTO msecret VALUES (42)",
    ] {
        ok(&mut s, sql);
    }
    let mut m = mysql_login(addrs.mysqlwire.as_ref().unwrap(), "msu", "pw");
    for sql in [
        "CREATE SQL SECURITY INVOKER VIEW mvi AS SELECT a FROM msecret",
        "CREATE ALGORITHM = MERGE DEFINER = `msu`@`localhost` SQL SECURITY INVOKER VIEW mvm AS \
         SELECT a FROM msecret",
        "CREATE SQL SECURITY DEFINER VIEW mvd AS SELECT a FROM msecret",
        "CREATE SQL SECURITY INVOKER VIEW mva AS SELECT a FROM msecret",
        "ALTER VIEW mva AS SELECT a + 1 AS a FROM msecret",
        "CREATE SQL SECURITY INVOKER VIEW mvr AS SELECT a FROM msecret",
        "CREATE OR REPLACE VIEW mvr AS SELECT a + 1 AS a FROM msecret",
        "CREATE SQL SECURITY INVOKER VIEW mvk AS SELECT a FROM msecret",
        "ALTER SQL SECURITY DEFINER VIEW mvk AS SELECT a + 1 AS a FROM msecret",
        "CREATE OR REPLACE ALGORITHM = MERGE SQL SECURITY INVOKER VIEW mvo AS \
         SELECT a FROM msecret",
    ] {
        my_sql::ok(&mut m, sql);
    }
    ok(
        &mut s,
        "GRANT SELECT ON mvi, mvm, mvd, mva, mvr, mvk, mvo TO mrd",
    );
    let mut r = scram_login(&pg_addr, "mrd", "pw");
    let denied = "42501 permission denied for table msecret";
    for v in ["mvi", "mvm", "mva", "mvo"] {
        assert_eq!(err(&mut r, &format!("SELECT a FROM {v}")), denied, "{v}");
    }
    assert_eq!(one(&mut r, "SELECT a FROM mvd"), "42");
    assert_eq!(one(&mut r, "SELECT a FROM mvr"), "43");
    assert_eq!(one(&mut r, "SELECT a FROM mvk"), "43");
}
