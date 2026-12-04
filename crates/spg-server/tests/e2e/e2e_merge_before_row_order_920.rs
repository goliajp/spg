//! 9.2.0 — MERGE writes each source row's action before the next source
//! row's BEFORE triggers fire, as PostgreSQL 18.6 does. It used to run every
//! UPDATE and DELETE action first and the INSERT actions after them, so a
//! BEFORE INSERT trigger reading the target saw rows a later source row
//! updated, a serial drawn by a trigger came out of order, and an INSERT
//! took a key an UPDATE of a later source row had not yet freed. Expected
//! values are PostgreSQL 18.6's.

use std::net::TcpStream;

use crate::e2e_drop_column_920::{err, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

fn rows(s: &mut TcpStream, sql: &str) -> String {
    ok(s, sql).join(" ")
}

const MERGE: &str = "merge into mt using (select * from src order by ord) s on mt.k = s.k";

#[test]
fn merge_before_triggers_see_earlier_source_rows() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "create table mt (k int primary key, v int)");
    ok(&mut s, "create table src (ord int, k int, v int)");
    ok(&mut s, "insert into mt values (2, 10)");
    ok(&mut s, "insert into src values (1, 1, 0), (2, 2, 100)");
    ok(
        &mut s,
        "create function bi() returns trigger language plpgsql as $$ begin \
         new.v := (select coalesce(sum(v), 0) from mt); return new; end $$",
    );
    ok(
        &mut s,
        "create trigger bi before insert on mt for each row execute function bi()",
    );
    let upsert = format!(
        "{MERGE} when matched then update set v = s.v \
         when not matched then insert values (s.k, s.v)"
    );
    // the INSERT's trigger runs before the later UPDATE is written
    ok(&mut s, &upsert);
    assert_eq!(rows(&mut s, "select k, v from mt order by k"), "1|10 2|100");
    // and after an earlier one
    ok(&mut s, "truncate mt");
    ok(&mut s, "insert into mt values (2, 10)");
    ok(&mut s, "update src set ord = 3 - ord");
    ok(&mut s, &upsert);
    assert_eq!(
        rows(&mut s, "select k, v from mt order by k"),
        "1|100 2|100"
    );
    // a BEFORE UPDATE trigger counts the rows earlier INSERT actions wrote
    ok(&mut s, "drop trigger bi on mt");
    ok(
        &mut s,
        "create function bu() returns trigger language plpgsql as $$ begin \
         new.v := (select count(*) from mt); return new; end $$",
    );
    ok(
        &mut s,
        "create trigger bu before update on mt for each row execute function bu()",
    );
    ok(&mut s, "truncate mt");
    ok(&mut s, "insert into mt values (2, 10)");
    ok(&mut s, "truncate src");
    ok(
        &mut s,
        "insert into src values (1, 1, 0), (2, 3, 0), (3, 2, 0)",
    );
    ok(&mut s, &upsert);
    assert_eq!(
        rows(&mut s, "select k, v from mt order by k"),
        "1|0 2|3 3|0"
    );
}

#[test]
fn merge_triggers_fire_in_source_order() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "create table mt (k int primary key, v int)");
    ok(&mut s, "create table src (ord int, k int, v int)");
    ok(&mut s, "create table mlog (seq serial, ev text)");
    ok(
        &mut s,
        "create function mtrg() returns trigger language plpgsql as $$ begin \
         insert into mlog (ev) values (tg_when || ' ' || tg_op || ' ' || coalesce(new.k, old.k)::text); \
         if tg_op = 'DELETE' then return old; end if; return new; end $$",
    );
    for when in ["before", "after"] {
        ok(
            &mut s,
            &format!(
                "create trigger m{when} {when} insert or update or delete on mt \
                 for each row execute function mtrg()"
            ),
        );
    }
    ok(&mut s, "insert into mt values (2, 20), (4, 40)");
    ok(&mut s, "truncate mlog restart identity");
    ok(
        &mut s,
        "insert into src values (1, 1, 1), (2, 2, 200), (3, 3, 3), (4, 4, -1), (5, 5, 5)",
    );
    let got = ok(
        &mut s,
        &format!(
            "{MERGE} when matched and s.v < 0 then delete \
             when matched then update set v = s.v \
             when not matched and s.k = 3 then insert values (s.k, s.v * 100) \
             when not matched then insert values (s.k, s.v) \
             returning merge_action(), s.ord, mt.k, mt.v"
        ),
    );
    assert_eq!(
        got.join(" "),
        "INSERT|1|1|1 UPDATE|2|2|200 INSERT|3|3|300 DELETE|4|4|40 INSERT|5|5|5"
    );
    assert_eq!(
        ok(&mut s, "select ev from mlog order by seq"),
        [
            "BEFORE INSERT 1",
            "BEFORE UPDATE 2",
            "BEFORE INSERT 3",
            "BEFORE DELETE 4",
            "BEFORE INSERT 5",
            "AFTER INSERT 1",
            "AFTER UPDATE 2",
            "AFTER INSERT 3",
            "AFTER DELETE 4",
            "AFTER INSERT 5",
        ]
    );
    assert_eq!(
        rows(&mut s, "select k, v from mt order by k"),
        "1|1 2|200 3|300 5|5"
    );
}

#[test]
fn merge_serial_drawn_in_source_order() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(
        &mut s,
        "create table ser (id serial primary key, k int unique, v int)",
    );
    ok(&mut s, "create table src (ord int, k int, v int)");
    ok(&mut s, "insert into ser (k, v) values (2, 0)");
    // each INSERT action's trigger sees the ids written before it
    ok(
        &mut s,
        "create function bmax() returns trigger language plpgsql as $$ begin \
         new.v := (select max(id) from ser); return new; end $$",
    );
    ok(
        &mut s,
        "create trigger bmax before insert on ser for each row execute function bmax()",
    );
    ok(
        &mut s,
        "insert into src values (1, 1, 0), (2, 2, 0), (3, 3, 0)",
    );
    ok(
        &mut s,
        "merge into ser using (select * from src order by ord) s on ser.k = s.k \
         when matched then update set id = 50 \
         when not matched then insert (k, v) values (s.k, s.v)",
    );
    assert_eq!(
        rows(&mut s, "select id, k, v from ser order by k"),
        "2|1|1 50|2|0 3|3|50"
    );
}

#[test]
fn merge_keys_are_checked_as_each_action_is_written() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "create table mt (k int primary key, v int)");
    ok(&mut s, "create table src (ord int, k int, v int)");
    let move_or_insert = format!(
        "{MERGE} when matched then update set k = 9 \
         when not matched then insert values (1, s.v)"
    );
    // an UPDATE frees key 1 for a later INSERT
    ok(&mut s, "insert into mt values (1, 1)");
    ok(&mut s, "insert into src values (1, 1, 0), (2, 5, 50)");
    ok(&mut s, &move_or_insert);
    assert_eq!(rows(&mut s, "select k, v from mt order by k"), "1|50 9|1");
    // an INSERT ahead of that UPDATE finds key 1 still taken
    ok(&mut s, "truncate mt");
    ok(&mut s, "insert into mt values (1, 1)");
    ok(&mut s, "update src set ord = 3 - ord");
    let e = err(&mut s, &move_or_insert);
    assert!(e.starts_with("23505"), "{e}");
    assert_eq!(rows(&mut s, "select k, v from mt order by k"), "1|1");
    let delete_or_move = format!(
        "{MERGE} when matched and s.v < 0 then delete \
         when matched then update set k = 2"
    );
    // a DELETE frees key 2 for a later UPDATE
    ok(&mut s, "truncate mt");
    ok(&mut s, "insert into mt values (1, 1), (2, 2)");
    ok(&mut s, "truncate src");
    ok(&mut s, "insert into src values (1, 2, -1), (2, 1, 0)");
    ok(&mut s, &delete_or_move);
    assert_eq!(rows(&mut s, "select k, v from mt order by k"), "2|1");
    // an UPDATE ahead of that DELETE finds key 2 still taken
    ok(&mut s, "truncate mt");
    ok(&mut s, "insert into mt values (1, 1), (2, 2)");
    ok(&mut s, "update src set ord = 3 - ord");
    let e = err(&mut s, &delete_or_move);
    assert!(e.starts_with("23505"), "{e}");
    assert_eq!(rows(&mut s, "select k, v from mt order by k"), "1|1 2|2");
}

#[test]
fn merge_affects_a_row_once() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "create table mt (k int primary key, v int)");
    ok(&mut s, "create table src (ord int, k int, v int)");
    ok(&mut s, "insert into mt values (1, 1)");
    ok(&mut s, "insert into src values (1, 1, 10), (2, 1, 20)");
    for then in [
        "when matched then update set v = s.v",
        "when matched and s.v = 10 then update set v = s.v when matched then delete",
        "when matched then delete",
    ] {
        let e = err(&mut s, &format!("{MERGE} {then}"));
        assert!(
            e.starts_with("21000") && e.contains("cannot affect row a second time"),
            "{then}: {e}"
        );
        assert_eq!(rows(&mut s, "select k, v from mt"), "1|1", "{then}");
    }
    // a second match that does nothing is not a second action
    ok(
        &mut s,
        &format!(
            "{MERGE} when matched and s.v = 10 then update set v = s.v when matched then do nothing"
        ),
    );
    assert_eq!(rows(&mut s, "select k, v from mt"), "1|10");
}

/// A row an earlier source row's triggers updated or deleted fails the
/// statement (27000) instead of being written again: writing it revived a
/// deleted row or left two live versions of one key.
#[test]
fn merge_refuses_a_row_a_trigger_already_changed() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "create table mt (k int primary key, v int)");
    ok(&mut s, "create table src (ord int, k int)");
    ok(&mut s, "insert into src values (1, 1), (2, 2)");
    let fired = "27000 tuple to be updated was already modified by an operation triggered by \
                 the current command";
    let unfired = "27000 tuple to be updated or deleted was already modified by an operation \
                   triggered by the current command";
    let (del, upd) = (
        "delete from mt where k = 2",
        "update mt set v = 9 where k = 2",
    );
    let (set, both) = (
        "then update set v = 1",
        "and s.k = 1 then update set v = 1 when matched then delete",
    );
    let cases = [
        ("update", del, "new", set, fired),
        ("update", upd, "new", set, fired),
        ("delete", del, "old", "then delete", fired),
        ("delete", upd, "old", "then delete", fired),
        // the second row's action fires no BEFORE trigger
        ("update", del, "new", both, unfired),
        ("update", upd, "new", both, unfired),
    ];
    for (event, change, keep, then, want) in cases {
        ok(&mut s, "truncate mt");
        ok(&mut s, "insert into mt values (1, 0), (2, 0)");
        ok(
            &mut s,
            &format!(
                "create or replace function tf() returns trigger language plpgsql as $$ begin \
                 if old.k = 1 then {change}; end if; return {keep}; end $$"
            ),
        );
        ok(
            &mut s,
            &format!("create trigger tf before {event} on mt for each row execute function tf()"),
        );
        let sql = format!("{MERGE} when matched {then}");
        let e = err(&mut s, &sql);
        assert_eq!(e, want, "{sql}");
        assert_eq!(
            rows(&mut s, "select k, v from mt order by k"),
            "1|0 2|0",
            "{sql}"
        );
        ok(&mut s, "drop trigger tf on mt");
    }
    // an INSERT action's trigger deletes a row a later source row updates
    ok(&mut s, "truncate mt");
    ok(&mut s, "insert into mt values (1, 0), (2, 0)");
    ok(&mut s, "truncate src");
    ok(&mut s, "insert into src values (1, 1), (2, 4), (3, 2)");
    ok(
        &mut s,
        "create function ti() returns trigger language plpgsql as $$ begin \
         if new.k = 4 then delete from mt where k = 2; end if; return new; end $$",
    );
    ok(
        &mut s,
        "create trigger ti before insert on mt for each row execute function ti()",
    );
    let e = err(
        &mut s,
        &format!(
            "{MERGE} when matched then update set v = 1 \
             when not matched then insert values (s.k, 7)"
        ),
    );
    assert_eq!(e, unfired);
    assert_eq!(rows(&mut s, "select k, v from mt order by k"), "1|0 2|0");
}
