//! A SELECT that writes and then fails leaves nothing, as PostgreSQL 18.6
//! leaves nothing: a call that writes, or a data-modifying WITH query, ran
//! before the error. Outside a transaction SPG kept what they wrote
//! (`select w(k), 1/(k-1) from src` failed and left a row in `log`; a WITH
//! DELETE cascading to a child table stayed deleted), since a SELECT was
//! never undone. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, q, unique_dir};

#[test]
fn a_select_that_wrote_and_failed_leaves_nothing() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create table log (x int)",
        "create table src (k int)",
        "insert into src values (1)",
        "create function w(x int) returns int language plpgsql as \
         $$ begin insert into log values (x); return x; end $$",
    ] {
        ok(&mut s, sql);
    }
    for sql in [
        "with c as (insert into src values (9) returning k) select k, w(2), 1/(k-9) from c",
        "with c as (insert into src values (9) returning k) select w(k), 1/(k-9) from c",
        "select w(k), 1/(k-1) from src",
        "select w(1) / (select count(*)::int - 1 from src)",
        "select lo_from_bytea(9100, 'x'), 1/(select count(*)::int - 1 from src)",
    ] {
        assert!(q(&mut s, sql).is_err(), "{sql}");
    }
    let left = "select (select count(*) from src), (select count(*) from log), \
                (select count(*) from pg_largeobject_metadata where oid = 9100)";
    assert_eq!(ok(&mut s, left), ["1|0|0"]);
    // a WITH query whose write reaches past its table: a sequence, a
    // cascade, a trigger
    for sql in [
        "create table s2 (id serial, v int)",
        "create table p (id int primary key)",
        "create table ch (id int references p on delete cascade)",
        "insert into p values (1), (2)",
        "insert into ch values (1), (2)",
        "create table tg (v int)",
        "create table tlog (v int)",
        "create function tf() returns trigger language plpgsql as \
         $$ begin insert into tlog values (new.v); return new; end $$",
        "create trigger t1 after insert on tg for each row execute function tf()",
    ] {
        ok(&mut s, sql);
    }
    for sql in [
        "with c as (insert into s2 (v) values (1) returning id) select 1/(id-1) from c",
        "with c as (delete from p where id = 1 returning id) select 1/(id-1) from c",
        "with c as (insert into tg values (1) returning v) select 1/(v-1) from c",
        "with c as (update p set id = id where id = 2 returning id) select 1/(id-2) from c",
    ] {
        assert!(q(&mut s, sql).is_err(), "{sql}");
    }
    let left = "select (select count(*) from s2), (select count(*) from p), \
                (select count(*) from ch), (select count(*) from tg), (select count(*) from tlog)";
    assert_eq!(ok(&mut s, left), ["0|2|2|0|0"]);
    // inside a transaction a savepoint takes it back
    ok(&mut s, "begin");
    ok(&mut s, "savepoint a");
    let fails = "select w(5) / (select count(*)::int - 1 from src)";
    assert!(q(&mut s, fails).is_err(), "{fails}");
    ok(&mut s, "rollback to a");
    assert_eq!(ok(&mut s, "select w(6)"), ["6"]);
    ok(&mut s, "commit");
    assert_eq!(
        ok(&mut s, "select string_agg(x::text, ',') from log"),
        ["6"]
    );
}
