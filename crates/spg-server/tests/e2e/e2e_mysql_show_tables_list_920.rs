//! 9.2.0 — which names MySQL 9.7.4 lists: a temporary table is in neither
//! SHOW TABLES nor `information_schema.tables`, not even one that hides a
//! table of its name; the order is by name; and an account sees only the
//! tables and views it holds some privilege on, or on a column of. The
//! `information_schema` views of columns and keys name to it only the
//! columns it may SELECT, INSERT, UPDATE or reference, and those of
//! indexes and constraints every one of such a table.

use std::net::TcpStream;

use crate::e2e_database_names_920::login as login_to;
use crate::e2e_mysql_privacy_920::{login, set_up};
use crate::e2e_mysqlwire_query::{auth_open_mode, exec_ok, query_rows, spawn};
use crate::e2e_table_locks_920::{ok, q, unique_dir};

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

/// The home database's tables are keyed by their bare names, which another
/// database's session must not read as names of its own.
#[test]
fn another_databases_tables_are_listed_whatever_is_in_front_of_them() {
    let dir = unique_dir();
    let (child, addrs) = crate::common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_pgwire()
        .with_mysqlwire()
        .spawn();
    let _guard = crate::common::ChildGuard(child);
    // a first table made over the PostgreSQL protocol names the database
    let mut pg = login_to(addrs.pgwire.as_ref().unwrap(), Some("spg")).unwrap();
    ok(&mut pg, "CREATE TABLE here (i int)");
    let mut s = auth_open_mode(addrs.mysqlwire.as_ref().unwrap());
    for sql in [
        "CREATE TABLE there_too (i INT)",
        "CREATE VIEW v AS SELECT i FROM here",
        "CREATE DATABASE ld",
        "USE ld",
        "CREATE TABLE there_too (i INT)",
        "CREATE TEMPORARY TABLE here (i INT)",
    ] {
        exec_ok(&mut s, sql);
    }
    let home = ["here", "there_too", "v"];
    assert_eq!(lines(&mut s, "SHOW TABLES FROM spg"), home);
    let listed = "SELECT table_name FROM information_schema.tables \
                  WHERE table_schema = 'spg' ORDER BY 1";
    assert_eq!(lines(&mut s, listed), home);
    assert_eq!(lines(&mut s, "SHOW TABLES"), ["there_too"]);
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

    // a temporary table does not tell of a hidden one it is named like
    exec_ok(&mut a, "USE spg");
    exec_ok(&mut a, "CREATE TEMPORARY TABLE pg_side (i INT)");
    exec_ok(&mut a, "CREATE TEMPORARY TABLE nosuch (i INT)");
    assert_eq!(lines(&mut a, "SHOW TABLES"), [""; 0]);
    let of_spg = "SELECT table_name FROM information_schema.tables WHERE table_schema = 'spg'";
    assert_eq!(lines(&mut a, of_spg), [""; 0]);
}

#[test]
fn the_information_schema_names_to_an_account_what_mysql_names() {
    let (_guard, mut pg, addr) = set_up();
    ok(&mut pg, "CREATE TABLE home_hidden (i int PRIMARY KEY)");
    let mut su = login(&addr, "su");
    for sql in [
        "CREATE DATABASE ld",
        "USE ld",
        "CREATE TABLE by_column (i INT PRIMARY KEY, j INT, k INT, UNIQUE KEY uj (j), CHECK (k > 0))",
        "CREATE TABLE by_delete (i INT PRIMARY KEY, j INT, UNIQUE KEY uj (j), CHECK (j > 0))",
        "CREATE TABLE by_refs (i INT PRIMARY KEY, j INT)",
        "CREATE TABLE by_select (i INT PRIMARY KEY, j INT, UNIQUE KEY uj (j), CHECK (j > 0))",
        "CREATE TABLE hidden (i INT PRIMARY KEY, j INT, UNIQUE KEY uj (j), CHECK (j > 0))",
        "CREATE TABLE hidden_child (i INT PRIMARY KEY, FOREIGN KEY (i) REFERENCES hidden (i))",
        "CREATE TABLE child (i INT PRIMARY KEY, FOREIGN KEY (i) REFERENCES hidden (i))",
        "CREATE VIEW hidden_view AS SELECT i FROM hidden",
        "CREATE VIEW part_view AS SELECT i, j FROM hidden",
        "CREATE VIEW shown_view AS SELECT i FROM hidden",
        "GRANT INSERT (j) ON by_column TO a",
        "GRANT DELETE ON by_delete TO a",
        "GRANT REFERENCES ON by_refs TO a",
        "GRANT SELECT ON by_select TO a",
        "GRANT SELECT ON child TO a",
        "GRANT SELECT (j) ON part_view TO a",
        "GRANT SELECT ON shown_view TO a",
        "CREATE DATABASE other",
        "CREATE TABLE other.x (i INT PRIMARY KEY)",
    ] {
        exec_ok(&mut su, sql);
    }
    let of = |view: &str, columns: &str| {
        format!(
            "SELECT {columns} FROM information_schema.{view} \
             WHERE table_schema IN ('spg', 'ld', 'other') ORDER BY 1"
        )
    };
    let tables = of("tables", "concat(table_schema, '.', table_name)");
    let columns = of("columns", "concat(table_name, '.', column_name)");
    let keyed = of("key_column_usage", "concat(table_name, '.', column_name)");
    let indexed = of("statistics", "concat(table_name, '.', column_name)");
    let constraints = of(
        "table_constraints",
        "concat(table_name, ' ', constraint_type)",
    );
    let checks = "SELECT count(*) FROM information_schema.check_constraints";
    let foreign = "SELECT table_name, referenced_table_name \
                   FROM information_schema.referential_constraints ORDER BY 1";
    // the same from any database
    for db in ["spg", "ld"] {
        let mut a = login(&addr, "a");
        exec_ok(&mut a, &format!("USE {db}"));
        for (sql, names) in [
            (
                &tables[..],
                &[
                    "ld.by_column",
                    "ld.by_delete",
                    "ld.by_refs",
                    "ld.by_select",
                    "ld.child",
                    "ld.part_view",
                    "ld.shown_view",
                ][..],
            ),
            (
                &columns,
                &[
                    "by_column.j",
                    "by_refs.i",
                    "by_refs.j",
                    "by_select.i",
                    "by_select.j",
                    "child.i",
                    "part_view.j",
                    "shown_view.i",
                ],
            ),
            (
                &keyed,
                &[
                    "by_column.j",
                    "by_refs.i",
                    "by_select.i",
                    "by_select.j",
                    "child.i",
                    "child.i",
                ],
            ),
            (
                &indexed,
                &[
                    "by_column.i",
                    "by_column.j",
                    "by_delete.i",
                    "by_delete.j",
                    "by_refs.i",
                    "by_select.i",
                    "by_select.j",
                    "child.i",
                ],
            ),
            (
                &constraints,
                &[
                    "by_column CHECK",
                    "by_column PRIMARY KEY",
                    "by_column UNIQUE",
                    "by_delete CHECK",
                    "by_delete PRIMARY KEY",
                    "by_delete UNIQUE",
                    "by_refs PRIMARY KEY",
                    "by_select CHECK",
                    "by_select PRIMARY KEY",
                    "by_select UNIQUE",
                    "child FOREIGN KEY",
                    "child PRIMARY KEY",
                ],
            ),
            (checks, &["3"]),
            (foreign, &["child|hidden"]),
        ] {
            assert_eq!(lines(&mut a, sql), names, "{db}: {sql}");
        }
    }
    // SELECT on every table there is
    let mut r = login(&addr, "r");
    assert_eq!(lines(&mut r, &tables).len(), 12);
    assert_eq!(lines(&mut r, checks), ["4"]);
}

/// A view is listed to its owner, whoever owns the views beside it.
#[test]
fn a_view_is_listed_to_its_owner() {
    let (_guard, mut pg, addr) = set_up();
    for sql in [
        "CREATE TABLE base (i int)",
        "CREATE VIEW own AS SELECT i FROM base",
        "CREATE VIEW of_b AS SELECT i FROM base",
        "CREATE VIEW of_su AS SELECT i FROM base",
        "ALTER VIEW own OWNER TO a",
        "ALTER VIEW of_b OWNER TO b",
    ] {
        ok(&mut pg, sql);
    }
    for (user, mine) in [("a", "own"), ("b", "of_b")] {
        let mut s = login(&addr, user);
        for sql in [
            "SHOW TABLES",
            "SELECT table_name FROM information_schema.tables WHERE table_schema = 'spg'",
            "SELECT table_name FROM information_schema.columns WHERE table_schema = 'spg'",
        ] {
            assert_eq!(lines(&mut s, sql), [mine], "{user}: {sql}");
        }
    }
}
