//! 9.2.0 — an index on an IMMUTABLE PL/pgSQL function whose body is more
//! than one RETURN is built, kept and searched as PostgreSQL 18.6 does
//! it. CREATE INDEX answered `a multi-statement plpgsql body needs the
//! engine`, because an index key is computed while the table is borrowed
//! for writing. An error in an index key is the error, not an internal
//! one.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{connect, err_detail, ok, unique_dir};

#[test]
fn an_index_on_a_plpgsql_function_is_kept_and_searched() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "create function fpi(x int) returns int language plpgsql immutable as \
         $$ declare y int; begin y := x; if y > 2 then y := y * 10; end if; return y * 2; end $$",
        "create function fpd(x int) returns int language plpgsql immutable as \
         $$ declare y int; begin y := 10 / x; return y; end $$",
        "create table k (n int primary key)",
        "insert into k values (1), (2), (3)",
        "create index k_fpi on k (fpi(n))",
        "create index k_fpd on k (fpd(n))",
        "insert into k values (4)",
        "update k set n = 5 where n = 1",
    ] {
        ok(&mut s, sql);
    }
    let zero = "22012 division by zero";
    assert_eq!(err_detail(&mut s, "insert into k values (0)").0, zero);
    assert_eq!(err_detail(&mut s, "update k set n = 0 where n = 2").0, zero);
    assert_eq!(ok(&mut s, "select n from k where fpi(n) = 4"), ["2"]);
    assert_eq!(ok(&mut s, "select n from k where fpi(n) = 100"), ["5"]);
    assert_eq!(
        ok(&mut s, "select n, fpi(n), fpd(n) from k order by n"),
        ["2|4|5", "3|60|3", "4|80|2", "5|100|2"]
    );
    ok(&mut s, "reindex table k");
    assert_eq!(ok(&mut s, "select n from k where fpi(n) = 60"), ["3"]);
    // a body that falls out of the bottom is PostgreSQL's 2F005, a key or not
    ok(
        &mut s,
        "create function fnr(x int) returns int language plpgsql immutable as \
         $$ begin if x > 100 then return 1; end if; end $$",
    );
    let fell = "2F005 control reached end of function without RETURN";
    assert_eq!(err_detail(&mut s, "select fnr(1)").0, fell);
    assert_eq!(err_detail(&mut s, "create index on k (fnr(n))").0, fell);
    for sql in ["create table z (n int)", "insert into z values (1), (0)"] {
        ok(&mut s, sql);
    }
    assert_eq!(err_detail(&mut s, "create index on z ((10 / n))").0, zero);
    assert_eq!(err_detail(&mut s, "create index on z (fpd(n))").0, zero);
    child.kill().unwrap();
    child.wait().unwrap();
}

// An expression index's keys compare text under the database's collation,
// as a query does: under en_US `'a' < 'B'`, under byte order not. Every
// release before 9.2.0 keyed them in byte order, and a lookup through the
// index answered 0 rows where 2000 match.
#[test]
fn an_index_key_compares_text_as_a_query_does() {
    let dir = unique_dir();
    let (mut child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .env("SPG_LC_COLLATE", "en_US.utf8")
        .spawn();
    let mut s = connect(&addrs.pgwire.expect("pgwire"));
    for sql in [
        "create function fcmp(s text) returns int language plpgsql immutable as \
         $$ declare r int; begin r := 0; if s < 'B' then r := 1; end if; return r; end $$",
        "create function fsq(s text) returns boolean language sql immutable as \
         'select s < ''B'''",
        "create function fr(x int) returns int language plpgsql immutable as \
         $$ declare y numeric; begin y := x / 2.0; return y; end $$",
        "create table c (s text, n int)",
        "insert into c select chr(97 + i % 3), i from generate_series(1, 3000) i",
        "create index on c ((s < 'B'))",
        "create index on c (fsq(s))",
        "create index on c (fcmp(s))",
        "create index on c (fr(n))",
        "analyze c",
        // no user function: one table keyed after its rows are in, one before
        "create table c2 (s text)",
        "insert into c2 select chr(97 + i % 3) from generate_series(1, 3000) i",
        "create index on c2 ((s < 'B'))",
        "create table c3 (s text)",
        "create index on c3 ((s < 'B'))",
        "insert into c3 select chr(97 + i % 3) from generate_series(1, 3000) i",
        "analyze c2",
        "analyze c3",
    ] {
        ok(&mut s, sql);
    }
    for sql in [
        "select count(*) from c where (s < 'B') = true",
        "select count(*) from c where fsq(s) = true",
        "select count(*) from c where fcmp(s) = 1",
        "select count(*) from c2 where (s < 'B') = true",
        "select count(*) from c3 where (s < 'B') = true",
    ] {
        assert_eq!(ok(&mut s, sql), ["2000"], "{sql}");
    }
    // the body's numeric is returned as the declared int, rounded
    assert_eq!(
        ok(&mut s, "select n from c where fr(n) = 2 order by n"),
        ["3", "4"]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

// A row whose delete committed before every open snapshot is in no
// snapshot's sight and enters no index, so its key is never computed: SPG
// computed it and failed the CREATE INDEX. One the building transaction
// deleted itself is still computed, as PostgreSQL 18.6 computes it.
#[test]
fn a_row_no_snapshot_sees_is_not_keyed() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "create table z (n int)",
        "insert into z values (1), (0)",
        "delete from z where n = 0",
        "create index z1 on z ((10 / n))",
        "create table y (n int)",
        "insert into y values (1), (0)",
        "begin",
        "delete from y where n = 0",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(ok(&mut s, "select n from z where 10 / n = 10"), ["1"]);
    assert_eq!(
        err_detail(&mut s, "create index y1 on y ((10 / n))").0,
        "22012 division by zero"
    );
    assert!(err_detail(&mut s, "select 1").0.starts_with("25P02 "));
    ok(&mut s, "rollback");
    assert_eq!(ok(&mut s, "select count(*) from y"), ["2"]);
    child.kill().unwrap();
    child.wait().unwrap();
}
