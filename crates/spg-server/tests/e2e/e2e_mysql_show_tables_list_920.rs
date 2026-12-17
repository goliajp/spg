//! 9.2.0 — which names MySQL 9.7.4 lists: a temporary table is in neither
//! SHOW TABLES nor `information_schema.tables`, not even one that hides a
//! table of its name; the order is by name; and an account sees only the
//! tables and views it holds some privilege on, or on a column of.

use std::net::TcpStream;

use crate::e2e_mysql_privacy_920::{login, set_up};
use crate::e2e_mysqlwire_query::{auth_open_mode, exec_ok, query_rows, spawn};
use crate::e2e_table_locks_920::{ok, q};

fn lines(s: &mut TcpStream, sql: &str) -> Vec<String> {
    let cell = |c: Option<String>| c.unwrap_or_else(|| "NULL".into());
    let row = |r: Vec<Option<String>>| r.into_iter().map(cell).collect::<Vec<_>>().join("|");
    query_rows(s, sql).into_iter().map(row).collect()
}

#[test]
fn no_listing_names_a_temporary_table() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    // the database a server starts with, then one created
    for sql in [
        "CREATE TABLE zz (i INT)",
        "CREATE TABLE aa (i INT)",
        "CREATE TEMPORARY TABLE cc (i INT)",
    ] {
        exec_ok(&mut s, sql);
    }
    assert_eq!(lines(&mut s, "SHOW TABLES"), ["aa", "zz"]);
    for sql in [
        "DROP TEMPORARY TABLE cc",
        "CREATE DATABASE ld",
        "USE ld",
        "CREATE TABLE mm (i INT)",
        "CREATE TABLE zz (i INT)",
        "CREATE TABLE aa (i INT)",
        "CREATE VIEW bb AS SELECT i FROM aa",
        "CREATE TEMPORARY TABLE cc (i INT)",
        // the table is listed, not the temporary one in front of it
        "CREATE TEMPORARY TABLE mm (t VARCHAR(3))",
    ] {
        exec_ok(&mut s, sql);
    }
    let all = ["aa", "bb", "mm", "zz"];
    for (sql, names) in [
        ("SHOW TABLES", &all[..]),
        ("SHOW TABLES FROM ld", &all),
        ("SHOW TABLES IN ld", &all),
        ("SHOW TABLES LIKE '%'", &all),
        ("SHOW TABLES LIKE 'c%'", &[]),
        ("SHOW TABLES LIKE '%temp%'", &[]),
        ("SHOW TABLES WHERE Tables_in_ld <> 'zz'", &all[..3]),
    ] {
        assert_eq!(lines(&mut s, sql), names, "{sql}");
    }
    let typed = ["aa|BASE TABLE", "bb|VIEW", "mm|BASE TABLE", "zz|BASE TABLE"];
    for (sql, rows) in [
        ("SHOW FULL TABLES", &typed[..]),
        (
            "SHOW FULL TABLES FROM ld WHERE Table_type = 'VIEW'",
            &typed[1..2],
        ),
        (
            "SELECT table_name, table_type FROM information_schema.tables \
             WHERE table_schema = 'ld' ORDER BY 1",
            &typed,
        ),
    ] {
        assert_eq!(lines(&mut s, sql), rows, "{sql}");
    }
}

#[test]
fn an_account_is_shown_the_tables_it_holds_a_privilege_on() {
    let (_guard, mut pg, addr) = set_up();
    let mut su = login(&addr, "su");
    for sql in [
        "CREATE DATABASE ld",
        "USE ld",
        "CREATE TABLE by_column (i INT, j INT)",
        "CREATE TABLE by_delete (i INT)",
        "CREATE TABLE by_select (i INT)",
        "CREATE TABLE hidden (i INT)",
        "CREATE VIEW hidden_view AS SELECT i FROM hidden",
        "CREATE VIEW shown_view AS SELECT i FROM hidden",
        "GRANT INSERT (j) ON by_column TO a",
        "GRANT DELETE ON by_delete TO a",
        "GRANT SELECT ON by_select TO a",
        "GRANT SELECT ON shown_view TO a",
    ] {
        exec_ok(&mut su, sql);
    }
    let mine = ["by_column", "by_delete", "by_select", "shown_view"];
    let mut a = login(&addr, "a");
    exec_ok(&mut a, "USE ld");
    assert_eq!(lines(&mut a, "SHOW TABLES"), mine);
    assert_eq!(lines(&mut a, "SHOW TABLES FROM ld LIKE 'hid%'"), [""; 0]);
    // SELECT on every table there is
    let mut r = login(&addr, "r");
    assert_eq!(lines(&mut r, "SHOW TABLES FROM ld").len(), 6);

    // a PostgreSQL session's SHOW TABLES, an extension, keeps its own answer
    ok(&mut pg, "CREATE TABLE pg_side (i INT)");
    assert_eq!(q(&mut pg, "SHOW TABLES").unwrap(), ["pg_side"]);
}
