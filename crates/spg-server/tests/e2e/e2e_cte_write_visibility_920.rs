//! What a data-modifying WITH query writes, the rest of its statement does
//! not see: PostgreSQL 18.6 reads every part of a statement, the functions
//! it calls too, as of the statement's start, and a WITH query's effect
//! shows only through its RETURNING. SPG wrote the WITH query into the
//! table first and ran the rest after it, 9.1.0 alike, so
//! `with c as (insert into src values (9) returning k) update src set
//! k = k * 100 where k = 9` updated the row the WITH query had just
//! inserted. Expected values are PostgreSQL 18.6's.

use std::net::TcpStream;

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

/// The rows `sql` answers, their columns joined with `|`, or its command
/// tag when it answers none.
fn answer(s: &mut TcpStream, sql: &str) -> Vec<String> {
    let msgs = crate::e2e_error_position_900::query(s, sql);
    assert!(!msgs.iter().any(|m| m.ty == b'E'), "{sql}: refused");
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    let rows: Vec<String> = (msgs.iter().filter(|m| m.ty == b'D'))
        .map(|d| {
            let n = u16::from_be_bytes([d.body[0], d.body[1]]) as usize;
            let (mut at, mut cols) = (2, Vec::new());
            for _ in 0..n {
                let len = i32::from_be_bytes(d.body[at..at + 4].try_into().unwrap()) as usize;
                cols.push(text(&d.body[at + 4..at + 4 + len]));
                at += 4 + len;
            }
            cols.join("|")
        })
        .collect();
    if !rows.is_empty() {
        return rows;
    }
    let done = msgs.iter().find(|m| m.ty == b'C').expect("CommandComplete");
    vec![text(&done.body[..done.body.len() - 1])]
}

#[test]
fn a_statement_reads_as_of_its_start() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let guard = crate::common::ChildGuard(child);
    for sql in [
        "create table src (k int)",
        "insert into src values (1), (2)",
        "create table dst (k int)",
        "create function cnt() returns bigint language sql volatile as \
         'select count(*) from src'",
        "create function cnt_s() returns bigint language sql stable as \
         'select count(*) from src'",
    ] {
        ok(&mut s, sql);
    }
    let src = "select string_agg(k::text, ',' order by k) from src";
    for (sql, want) in [
        (
            "with c as (insert into src values (7) returning k) select count(*) from src",
            &["2"][..],
        ),
        (
            "with c as (delete from src where k = 1 returning k) \
             select count(*), (select count(*) from c) from src",
            &["3|1"],
        ),
        (
            "with c as (update src set k = k + 10 returning k) \
             select string_agg(k::text, ',' order by k) from src",
            &["2,7"],
        ),
        (src, &["12,17"]),
        (
            "with c as (insert into src values (8) returning k) insert into dst select k from src",
            &["INSERT 0 2"],
        ),
        (
            "select string_agg(k::text, ',' order by k) from dst",
            &["12,17"],
        ),
        (
            "with c as (insert into src values (9) returning k) \
             update src set k = k * 100 where k = 9",
            &["UPDATE 0"],
        ),
        (src, &["8,9,12,17"]),
        (
            "with c as (insert into src values (5) returning k) select cnt(), cnt_s()",
            &["4|4"],
        ),
        (
            "with c as (insert into src values (6) returning k) \
             select k, (select count(*) from src) from c",
            &["6|5"],
        ),
    ] {
        assert_eq!(answer(&mut s, sql), want, "{sql}");
    }
    // nor does one WITH query see what another wrote
    for (sql, want) in [
        ("create table t (k int)", &["CREATE TABLE"][..]),
        ("insert into t values (1)", &["INSERT 0 1"]),
        (
            "with a as (insert into t values (2) returning k), \
             b as (select count(*) as n from t) select n from b",
            &["1"],
        ),
        (
            "with a as (delete from t returning k), \
             b as (insert into t select count(*) + 10 from t returning k) select k from b",
            &["12"],
        ),
        ("select string_agg(k::text, ',' order by k) from t", &["12"]),
    ] {
        assert_eq!(answer(&mut s, sql), want, "{sql}");
    }
    // a row the WITH query changed and the outer statement would change too:
    // PostgreSQL's documentation leaves which change wins unpredictable, and
    // SPG keeps the WITH query's, never both (a row is not doubled); there
    // PostgreSQL 18.6 answers UPDATE 2 and 3,101,102, then UPDATE 1 bringing
    // the deleted row back as 1003
    for (sql, want) in [
        ("create table d (k int)", &["CREATE TABLE"][..]),
        ("insert into d values (1), (2), (3)", &["INSERT 0 3"]),
        (
            "with c as (update d set k = k + 10 where k = 1 returning k) \
             update d set k = k + 100 where k <= 2",
            &["UPDATE 1"],
        ),
        (
            "select string_agg(k::text, ',' order by k) from d",
            &["3,11,102"],
        ),
        (
            "with c as (delete from d where k = 3 returning k) \
             update d set k = k + 1000 where k = 3",
            &["UPDATE 0"],
        ),
        (
            "with c as (update d set k = 0 where k = 11 returning k) delete from d where k = 11",
            &["DELETE 0"],
        ),
        (
            "select string_agg(k::text, ',' order by k) from d",
            &["0,102"],
        ),
    ] {
        assert_eq!(answer(&mut s, sql), want, "{sql}");
    }
    // an AFTER trigger runs once the statement has, and reads its writes
    for sql in [
        "create table tg (v int)",
        "create table tlog (n bigint, seen bigint)",
        "create function ta() returns trigger language plpgsql as \
         $$ begin insert into tlog values (new.v, (select count(*) from tg)); return new; end $$",
        "create trigger t_after after insert on tg for each row execute function ta()",
        "insert into tg values (100)",
    ] {
        ok(&mut s, sql);
    }
    let fired = "with c as (insert into tg values (1), (2) returning v) select count(*) from c";
    assert_eq!(ok(&mut s, fired), ["2"]);
    let log = "select n, seen from tlog order by n";
    assert_eq!(ok(&mut s, log), ["1|3", "2|3", "100|1"]);
    // in a transaction: its earlier statements' writes show, this one's
    // WITH query's do not, and a savepoint takes them back
    for (sql, want) in [
        ("create table x (k int)", &["CREATE TABLE"][..]),
        ("insert into x values (1), (2)", &["INSERT 0 2"]),
        ("begin", &["BEGIN"]),
        ("insert into x values (3)", &["INSERT 0 1"]),
        (
            "with c as (insert into x values (7) returning k) select count(*) from x",
            &["3"],
        ),
        ("savepoint a", &["SAVEPOINT"]),
        (
            "with c as (delete from x where k = 1 returning k) select count(*) from x",
            &["4"],
        ),
        ("select count(*) from x", &["3"]),
        ("rollback to a", &["ROLLBACK"]),
        ("select count(*) from x", &["4"]),
        ("commit", &["COMMIT"]),
    ] {
        assert_eq!(answer(&mut s, sql), want, "{sql}");
    }
    // a crash: what was logged replays to the same tables
    drop(s);
    drop(guard);
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    assert_eq!(ok(&mut s, src), ["5,6,8,9,12,17"], "after a crash");
    assert_eq!(
        ok(
            &mut s,
            "select string_agg(k::text, ',' order by k) from dst"
        ),
        ["12,17"],
        "after a crash"
    );
    let x = "select string_agg(k::text, ',' order by k) from x";
    assert_eq!(ok(&mut s, x), ["1,2,3,7"], "after a crash");
}
