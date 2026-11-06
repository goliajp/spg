//! 9.2.0 — two values PostgreSQL 18.6 refuses that SPG took. `""` is no
//! name, wherever a name goes (`SET search_path = ""` was accepted), and
//! is refused where it is written, as any token the lexer stops at now is;
//! MySQL's `""` is still an empty string.
//! Each name `temp_tablespaces` lists must be a tablespace, so
//! `'x, y'`, one name, is refused; ALTER ROLE … SET keeps the value with a
//! notice, as there. Expected values are PostgreSQL 18.6's.

use crate::e2e_collations_920::notices;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn an_empty_quoted_name_is_refused_where_it_is_written() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let s = &mut s;
    ok(s, "create table va (x int)");
    for (sql, at) in [
        ("set search_path = \"\"", "19"),
        ("select 1 as \"\"", "13"),
        ("create table \"\" (a int)", "14"),
        ("select * from \"\"", "15"),
        ("select \"\" from va", "8"),
        ("create table zq (\"\" int)", "18"),
    ] {
        let msgs = query(s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(
            (
                field(&e.body, b'C'),
                field(&e.body, b'M'),
                field(&e.body, b'P')
            ),
            (
                Some("42601".into()),
                Some("zero-length delimited identifier at or near \"\"\"\"".into()),
                Some(at.into())
            ),
            "{sql}"
        );
    }
    assert_eq!(ok(s, "select 1 as \"a\"\"b\""), ["1"]);
    // any token the lexer stops at is where the error points
    for (sql, at) in [
        ("select 'abc", "8"),
        ("select \"abc", "8"),
        ("select 123abc", "8"),
        ("select 0x", "8"),
        ("select 1 /* abc", "10"),
    ] {
        let msgs = query(s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'P').as_deref(), Some(at), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn mysql_reads_an_empty_double_quoted_string() {
    let dir = unique_dir();
    let (_child, addr) = {
        let (child, addrs) = crate::common::ServerBuilder::new()
            .arg_path(&dir.join("d.spgdb"))
            .with_mysqlwire()
            .spawn();
        (crate::common::ChildGuard(child), addrs.mysqlwire.unwrap())
    };
    let mut s = crate::e2e_mysqlwire_query::auth_open_mode(&addr);
    assert_eq!(
        crate::e2e_mysqlwire_query::query_scalar(&mut s, "select concat(\"\", 'a')"),
        "a"
    );
}

#[test]
fn temp_tablespaces_names_tablespaces() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let s = &mut s;
    for (sql, name) in [
        ("set temp_tablespaces = 'x, y'", "x, y"),
        ("set temp_tablespaces = x, y", "x"),
        ("set temp_tablespaces = \"PG_DEFAULT\"", "PG_DEFAULT"),
        (
            "select set_config('temp_tablespaces', 'nosuch', false)",
            "nosuch",
        ),
    ] {
        assert_eq!(
            err_detail(s, sql).0,
            format!("42704 tablespace \"{name}\" does not exist"),
            "{sql}"
        );
    }
    ok(s, "begin");
    assert_eq!(
        err_detail(s, "set local temp_tablespaces = nosuch").0,
        "42704 tablespace \"nosuch\" does not exist"
    );
    ok(s, "rollback");
    for (sql, shown) in [
        ("set temp_tablespaces = 'pg_default'", "pg_default"),
        (
            "set temp_tablespaces = pg_default, pg_global",
            "pg_default, pg_global",
        ),
        ("set temp_tablespaces = ''", "\"\""),
    ] {
        ok(s, sql);
        assert_eq!(ok(s, "show temp_tablespaces"), [shown], "{sql}");
    }
    ok(s, "create role vr");
    ok(s, "create database tdb");
    for sql in [
        "alter role vr set temp_tablespaces = 'nosuch'",
        "alter database tdb set temp_tablespaces = nosuch",
    ] {
        let warned: Vec<String> = notices(s, sql).into_iter().map(|(m, _)| m).collect();
        assert_eq!(warned, ["tablespace \"nosuch\" does not exist"], "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
