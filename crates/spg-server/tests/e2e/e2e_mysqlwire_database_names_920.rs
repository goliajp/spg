//! 9.2.0 — a MySQL name `db.t` is table `t` of database `db`, whichever
//! database the session is on, as MySQL 9.7 reads it: reads and writes
//! reach that table, CREATE TABLE makes it there, a database there is
//! none of answers 1049 `Unknown database`, and a missing table of one
//! that exists 1146 naming that database. SPG dropped the database part,
//! so `insert into a.t` in database `b` wrote `b.t`, without an error.

use std::time::Duration;

use crate::common;
use crate::e2e_mysqlwire_query::{
    auth_open_mode, auth_open_mode_with_db, column_names, err_of, exec_ok, query_rows,
    query_scalar, spawn,
};
use crate::e2e_mysqlwire_stmt::{read_prepare_ok, send_prepare};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_qualified_name_reaches_its_database() {
    let dir = unique_dir();
    let spawn = || {
        let (raw, addrs) = common::ServerBuilder::new()
            .arg_path(&dir.join("d.spgdb"))
            .with_mysqlwire()
            .spawn();
        (common::ChildGuard(raw), addrs)
    };
    let (mut guard, addrs) = spawn();
    let mut my = auth_open_mode_with_db(&addrs.mysqlwire.expect("mysql"), "app");
    my.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    for sql in [
        "CREATE DATABASE a",
        "USE a",
        "CREATE TABLE t (x int)",
        "INSERT INTO t VALUES (1)",
        "CREATE DATABASE b",
        "USE b",
        "CREATE TABLE t (x int)",
        "INSERT INTO t VALUES (2), (3)",
        "INSERT INTO a.t VALUES (10)",
        "UPDATE a.t SET x = x + 1 WHERE x = 10",
        "CREATE TABLE a.t2 (y int)",
        "INSERT INTO a.t2 VALUES (5)",
    ] {
        exec_ok(&mut my, sql);
    }
    assert_eq!(query_scalar(&mut my, "SELECT COUNT(*) FROM t"), "2");
    assert_eq!(err_of(&mut my, "SELECT COUNT(*) FROM nosuch.t").0, 1049);
    assert_eq!(
        err_of(&mut my, "SELECT COUNT(*) FROM a.nosuch"),
        (
            1146,
            "42S02".to_string(),
            "Table 'a.nosuch' doesn't exist".to_string()
        )
    );
    assert_eq!(err_of(&mut my, "CREATE TABLE nosuch.t (x int)").0, 1049);
    let _ = guard.0.kill();
    let _ = guard.0.wait();
    let (_guard, addrs) = spawn();
    let mut my = auth_open_mode_with_db(&addrs.mysqlwire.expect("mysql"), "app");
    exec_ok(&mut my, "USE a");
    assert_eq!(
        query_scalar(&mut my, "SELECT GROUP_CONCAT(x ORDER BY x) FROM t"),
        "1,11"
    );
    assert_eq!(query_scalar(&mut my, "SELECT GROUP_CONCAT(y) FROM t2"), "5");
    assert_eq!(
        query_scalar(&mut my, "SELECT GROUP_CONCAT(x ORDER BY x) FROM b.t"),
        "2,3"
    );
    // a DROP names its database too
    exec_ok(&mut my, "USE b");
    exec_ok(&mut my, "CREATE TABLE t2 (z int)");
    exec_ok(&mut my, "DROP TABLE a.t2");
    assert_eq!(err_of(&mut my, "SELECT COUNT(*) FROM a.t2").0, 1146);
    assert_eq!(query_scalar(&mut my, "SELECT COUNT(*) FROM t2"), "0");
}

/// MySQL's information_schema lists every database's objects under its
/// own name; SPG listed only the session's database, and every object
/// under the session's name. The datadir's own database is listed under
/// the name it was given (here `POSTGRES_DB`).
#[test]
fn information_schema_lists_every_database() {
    let dir = unique_dir();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_mysqlwire()
        .env("POSTGRES_DB", "app")
        .spawn();
    let _guard = common::ChildGuard(raw);
    let mut my = auth_open_mode_with_db(&addrs.mysqlwire.expect("mysql"), "app");
    my.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    for sql in [
        "CREATE TABLE h (k int PRIMARY KEY)",
        "CREATE DATABASE a",
        "USE a",
        "CREATE TABLE p (id int PRIMARY KEY, v int, CHECK (v > 0))",
        "CREATE TABLE c (id int PRIMARY KEY, pid int, FOREIGN KEY (pid) REFERENCES p (id))",
    ] {
        exec_ok(&mut my, sql);
    }
    let listed = |my: &mut _, view: &str, cols: &str| {
        query_scalar(
            my,
            &format!(
                "SELECT GROUP_CONCAT({cols} ORDER BY {cols} SEPARATOR ' ') \
                 FROM information_schema.{view} WHERE table_schema IN ('app', 'a')"
            ),
        )
    };
    for db in ["a", "app"] {
        exec_ok(&mut my, &format!("USE {db}"));
        let tables = listed(&mut my, "tables", "CONCAT(table_schema, '.', table_name)");
        assert_eq!(tables, "a.c a.p app.h", "from {db}");
        let stats = listed(
            &mut my,
            "statistics",
            "CONCAT(table_schema, '.', table_name, '.', index_name)",
        );
        assert_eq!(
            stats, "a.c.pid a.c.PRIMARY a.p.PRIMARY app.h.PRIMARY",
            "from {db}"
        );
        let cons = listed(
            &mut my,
            "table_constraints",
            "CONCAT(constraint_schema, '.', constraint_name)",
        );
        assert_eq!(
            cons, "a.c_ibfk_1 a.p_chk_1 a.PRIMARY a.PRIMARY app.PRIMARY",
            "from {db}"
        );
        let cols = listed(
            &mut my,
            "columns",
            "CONCAT(table_schema, '.', table_name, '.', column_name)",
        );
        assert_eq!(cols, "a.c.id a.c.pid a.p.id a.p.v app.h.k", "from {db}");
    }
    // an index's prefix and order are its own table's, read from another database
    exec_ok(&mut my, "USE app");
    exec_ok(
        &mut my,
        "CREATE TABLE h2 (k int, name varchar(20), KEY kn (name(4)), KEY kd (k DESC))",
    );
    exec_ok(&mut my, "USE a");
    let parts = query_scalar(
        &mut my,
        "SELECT GROUP_CONCAT(CONCAT(index_name, ':', collation, ':', IFNULL(sub_part, '-')) \
         ORDER BY index_name SEPARATOR ' ') FROM information_schema.statistics \
         WHERE table_schema = 'app' AND table_name = 'h2'",
    );
    assert_eq!(parts, "kd:D:- kn:A:4");
}

/// MySQL drops the database a session is on, and another connection's
/// presence in it does not stop the drop; the session is then on none.
/// SPG refused both, as PostgreSQL does.
#[test]
fn a_session_drops_the_database_it_is_on() {
    let dir = unique_dir();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_mysqlwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let addr = addrs.mysqlwire.expect("mysql");
    let mut my = auth_open_mode_with_db(&addr, "app");
    my.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    for sql in ["CREATE DATABASE b", "USE b", "CREATE TABLE t (x int)"] {
        exec_ok(&mut my, sql);
    }
    // connected to `b`, which is what another session's activity names
    let mut other = auth_open_mode_with_db(&addr, "b");
    assert_eq!(query_scalar(&mut other, "SELECT DATABASE()"), "b");
    exec_ok(&mut my, "DROP DATABASE b");
    assert_eq!(query_scalar(&mut my, "SELECT DATABASE() IS NULL"), "1");
    assert_eq!(err_of(&mut my, "SELECT COUNT(*) FROM b.t").0, 1049);
    exec_ok(&mut my, "CREATE DATABASE b");
    exec_ok(&mut my, "USE b");
    assert_eq!(err_of(&mut my, "SELECT COUNT(*) FROM t").0, 1146);
}

/// An unqualified name is looked for in the session's database only. A
/// MySQL session's lookup without regard to case reached a namesake in
/// the datadir's own database from any database CREATE DATABASE made;
/// and a qualified name now matches without regard to case, as MySQL's
/// `lower_case_table_names = 1` does.
#[test]
fn a_name_stays_in_its_database_whatever_its_case() {
    let dir = unique_dir();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_mysqlwire()
        .env("POSTGRES_DB", "app")
        .spawn();
    let _guard = common::ChildGuard(raw);
    let mut my = auth_open_mode_with_db(&addrs.mysqlwire.expect("mysql"), "app");
    my.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    for sql in [
        "CREATE TABLE h (x int)",
        "CREATE DATABASE d1",
        "USE d1",
        "CREATE TABLE `Mx` (x int)",
    ] {
        exec_ok(&mut my, sql);
    }
    assert_eq!(err_of(&mut my, "SELECT COUNT(*) FROM h").0, 1146);
    assert_eq!(err_of(&mut my, "INSERT INTO h VALUES (1)").0, 1146);
    exec_ok(&mut my, "USE app");
    exec_ok(&mut my, "INSERT INTO D1.MX VALUES (5)");
    exec_ok(&mut my, "UPDATE d1.`mX` SET x = x + 1");
    assert_eq!(query_scalar(&mut my, "SELECT x FROM d1.mx"), "6");
}

/// A duplicate key in a database CREATE DATABASE made names its table as
/// MySQL does; the message carried the table's storage key, whose NUL
/// separators cut it short at the client (`for key 'ig`).
#[test]
fn a_duplicate_key_names_its_table() {
    let dir = unique_dir();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_mysqlwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let mut my = auth_open_mode_with_db(&addrs.mysqlwire.expect("mysql"), "app");
    my.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    for sql in [
        "CREATE DATABASE ig",
        "USE ig",
        "CREATE TABLE t (id int PRIMARY KEY, u int UNIQUE)",
        "INSERT INTO t VALUES (1, 1), (2, 2)",
    ] {
        exec_ok(&mut my, sql);
    }
    let dup = |my: &mut _, sql| err_of(my, sql).2;
    assert_eq!(
        dup(&mut my, "UPDATE t SET u = 2 WHERE id = 1"),
        "Duplicate entry '2' for key 't.u'"
    );
    assert_eq!(
        dup(&mut my, "INSERT INTO t VALUES (2, 9)"),
        "Duplicate entry '2' for key 't.PRIMARY'"
    );
}

/// A MySQL transaction in a database CREATE DATABASE made commits: its
/// tables were noted by the names it wrote, which the commit then looked
/// up as keys, and failed with `could not serialize access … relation "t"
/// does not exist`, its writes lost (9.1.0 committed them).
#[test]
fn a_transaction_in_a_created_database_commits() {
    let dir = unique_dir();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_mysqlwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let addr = addrs.mysqlwire.expect("mysql");
    let mut my = auth_open_mode_with_db(&addr, "app");
    my.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    for sql in [
        "CREATE DATABASE tq",
        "USE tq",
        "CREATE TABLE t (id int PRIMARY KEY, s varchar(10))",
        "BEGIN",
        "INSERT INTO t VALUES (1, 'a')",
        "COMMIT",
        "BEGIN",
        "UPDATE t SET s = 'b'",
        "INSERT INTO t VALUES (2, 'c')",
    ] {
        exec_ok(&mut my, sql);
    }
    // another connection commits while this transaction is open
    let mut other = auth_open_mode_with_db(&addr, "tq");
    exec_ok(&mut other, "INSERT INTO t VALUES (3, 'd')");
    exec_ok(&mut my, "INSERT INTO t VALUES (4, 'e')");
    exec_ok(&mut my, "COMMIT");
    assert_eq!(
        query_scalar(
            &mut other,
            "SELECT GROUP_CONCAT(CONCAT(id, s) ORDER BY id) FROM t"
        ),
        "1b,2c,3d,4e"
    );
}

#[test]
fn show_databases_like_matches_names_case_sensitively() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    for name in ["listing_a", "listing_b", "listingx"] {
        exec_ok(&mut s, &format!("CREATE DATABASE {name}"));
    }
    let sql = r"SHOW DATABASES LIKE 'listing\\_%'";
    send_prepare(&mut s, sql);
    let (_, columns, params) = read_prepare_ok(&mut s);
    assert_eq!((columns, params), (1, 0));
    assert_eq!(column_names(&mut s, sql), [r"Database (listing\_%)"]);
    assert_eq!(
        query_rows(&mut s, sql),
        [
            vec![Some(String::from("listing_a"))],
            vec![Some(String::from("listing_b"))]
        ],
    );
    assert_eq!(
        query_scalar(&mut s, "SHOW SCHEMAS LIKE 'listing_a'"),
        "listing_a",
    );
    let no_rows: Vec<Vec<Option<String>>> = Vec::new();
    assert_eq!(
        query_rows(&mut s, "SHOW DATABASES LIKE 'LISTING%'"),
        no_rows
    );
    assert_eq!(query_rows(&mut s, "SHOW DATABASES LIKE 'missing'"), no_rows);
    assert_eq!(column_names(&mut s, "SHOW DATABASES"), ["Database"]);
}
