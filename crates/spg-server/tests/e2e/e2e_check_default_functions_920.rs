//! 9.2.0 — a CHECK constraint or a column DEFAULT that calls a user
//! function runs it, as PostgreSQL 18.6 does: every INSERT into such a
//! table answered `function fsi(integer) does not exist`, an SQL function
//! and a PL/pgSQL one alike (9.1.0 the same, worded as an internal
//! error). A function that only reads a large object is no function that
//! writes, so a CHECK may call it.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn a_check_or_a_default_calls_a_user_function() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "create function fsi(x int) returns int language sql as 'select x'",
        "create function fpi(x int) returns int language plpgsql as $$ begin return x; end $$",
        "create function fpm(x int) returns int language plpgsql as \
         $$ declare y int; begin y := x; return y + 1; end $$",
        "create function fo(x oid) returns int language plpgsql as $$ begin return 1; end $$",
        "create table k (n int check (fsi(n) > 0) check (fpi(n) > 0) check (fpm(n) > 1), \
         o oid check (fo(o) > 0))",
        "insert into k values (1, 5)",
    ] {
        ok(&mut s, sql);
    }
    let violated = |row: &str| {
        (
            "23514 new row for relation \"k\" violates check constraint \"k_n_check\"".to_string(),
            format!("Failing row contains ({row})."),
        )
    };
    assert_eq!(
        err_detail(&mut s, "insert into k values (0, 5)"),
        violated("0, 5")
    );
    assert_eq!(err_detail(&mut s, "update k set n = -1"), violated("-1, 5"));
    assert_eq!(ok(&mut s, "select n, o from k"), ["1|5"]);
    for sql in [
        "create table c (a int default fpi(5), b int default fo(5), m int default fpm(5), \
         s int default fsi(7))",
        "insert into c default values",
        "insert into c (a) values (1)",
        "insert into c (a, m) values (2, default)",
        "insert into c values (3, default)",
        "insert into c values (4)",
        "update c set m = 0",
        "update c set m = default where a < 3",
        "alter table c add column z int default fpm(1)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(&mut s, "select * from c order by a"),
        [
            "1|1|6|7|2",
            "2|1|6|7|2",
            "3|1|0|7|2",
            "4|1|0|7|2",
            "5|1|0|7|2"
        ]
    );
    for sql in [
        "select lo_from_bytea(9001, 'abc')",
        "create function e(x oid) returns int language plpgsql as \
         $$ declare b bytea; begin b := lo_get(x); return length(b); end $$",
        "create table t (o oid check (e(o) > 0), n int default e(9001))",
        "insert into t (o) values (9001)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(ok(&mut s, "select o, n from t"), ["9001|3"]);
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_saved_check_cast_error_has_no_position_in_the_write() {
    use crate::common::ChildGuard;
    use crate::e2e_error_position_900::refused;

    let (child, mut s) = start(&unique_dir());
    let _child = ChildGuard(child);
    for sql in [
        "CREATE FUNCTION check_value(int) RETURNS int LANGUAGE SQL IMMUTABLE AS 'SELECT $1'",
        "CREATE TABLE check_sample (s text, CHECK (check_value(s::int) <> 6))",
        "INSERT INTO check_sample VALUES ('3')",
    ] {
        ok(&mut s, sql);
    }
    let message = "invalid input syntax for type integer: \"A\"";
    for sql in [
        "INSERT INTO check_sample VALUES ('A')",
        "UPDATE check_sample SET s = 'A'",
    ] {
        assert_eq!(refused(&mut s, sql), ("22P02".into(), message.into(), None));
    }
    let sql = "INSERT INTO check_sample SELECT 'A'::int::text";
    let at = sql.find("'A'").unwrap() + 1;
    assert_eq!(
        refused(&mut s, sql),
        ("22P02".into(), message.into(), Some(at.to_string()))
    );
    assert_eq!(ok(&mut s, "SELECT s FROM check_sample"), ["3"]);
}

#[test]
fn a_saved_check_cast_keeps_mysql_datetime_error() {
    use crate::common::{ChildGuard, ServerBuilder};
    use crate::e2e_mysql_lock_tables_blocks_writer_920::{connect, ok, run};

    let dir = unique_dir();
    let (child, addresses) = ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_mysqlwire()
        .spawn();
    let _child = ChildGuard(child);
    let mut s = connect(&addresses.mysqlwire.unwrap());
    ok(
        &mut s,
        "CREATE TABLE check_wire (s varchar(10), CHECK (s::date IS NOT NULL))",
    );
    assert_eq!(
        run(&mut s, "INSERT INTO check_wire VALUES ('2020-99-99')"),
        Err(1292)
    );
    assert_eq!(ok(&mut s, "SELECT count(*) FROM check_wire"), ["0"]);
}
