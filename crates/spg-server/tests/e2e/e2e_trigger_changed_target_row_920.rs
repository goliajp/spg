//! 9.2.0 — a plain UPDATE or DELETE whose BEFORE row trigger updates or
//! deletes another row the statement goes on to write fails with 27000, as
//! on PostgreSQL 18.6. It used to write that row again: UPDATE left two live
//! versions of one primary key or revived a deleted row, and DELETE left the
//! trigger's new version behind. Expected values are PostgreSQL 18.6's.

use std::net::TcpStream;

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

const MESSAGE: &str =
    "tuple to be updated was already modified by an operation triggered by the current command";
const HINT: &str = "Consider using an AFTER trigger instead of a BEFORE trigger to propagate changes to other rows.";

fn rows(s: &mut TcpStream, sql: &str) -> String {
    ok(s, sql).join(" ")
}

fn refused(s: &mut TcpStream, sql: &str) {
    let msgs = query(s, sql);
    let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
    assert_eq!(field(&e.body, b'C').as_deref(), Some("27000"), "{sql}");
    assert_eq!(field(&e.body, b'M').as_deref(), Some(MESSAGE), "{sql}");
    assert_eq!(field(&e.body, b'H').as_deref(), Some(HINT), "{sql}");
}

/// `(src, dst, op)`: the trigger on row `src` updates (`u`) or deletes row `dst`.
fn set_up(s: &mut TcpStream, change: (i32, i32, &str)) {
    ok(s, "truncate mt");
    ok(s, "truncate cfg");
    ok(s, "insert into mt values (1, 0), (2, 0)");
    let (src, dst, op) = change;
    ok(s, &format!("insert into cfg values ({src}, {dst}, '{op}')"));
}

#[test]
fn a_trigger_changing_a_row_the_statement_writes_fails_it() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "create table mt (k int primary key, v int)");
    ok(&mut s, "create table cfg (src int, dst int, op text)");
    ok(
        &mut s,
        "create function tb() returns trigger language plpgsql as $$ declare c record; begin \
         for c in select * from cfg where src = old.k loop \
         if c.op = 'u' then update mt set v = 9 where k = c.dst; \
         else delete from mt where k = c.dst; end if; end loop; \
         if tg_op = 'DELETE' then return old; end if; return new; end $$",
    );
    for event in ["update", "delete"] {
        ok(
            &mut s,
            &format!("create trigger t before {event} on mt for each row execute function tb()"),
        );
        let sql = match event {
            "update" => "update mt set v = 1",
            _ => "delete from mt",
        };
        // a later row, and for UPDATE the row itself
        let mut changes = vec![(1, 2, "u"), (1, 2, "d")];
        if event == "update" {
            changes.push((1, 1, "d"));
        }
        for change in changes {
            set_up(&mut s, change);
            refused(&mut s, sql);
            let got = rows(&mut s, "select k, v from mt order by k");
            assert_eq!(got, "1|0 2|0", "{sql} {change:?}");
            // inside a transaction block the statement fails the same way
            set_up(&mut s, change);
            ok(&mut s, "begin");
            refused(&mut s, sql);
            ok(&mut s, "rollback");
            let got = rows(&mut s, "select k, v from mt order by k");
            assert_eq!(got, "1|0 2|0", "{sql} {change:?} in a block");
        }
        ok(&mut s, "drop trigger t on mt");
    }
}

#[test]
fn a_trigger_changing_other_rows_or_a_with_query_change_is_not_refused() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "create table mt (k int primary key, v int)");
    ok(&mut s, "create table cfg (src int, dst int, op text)");
    ok(
        &mut s,
        "create function tb() returns trigger language plpgsql as $$ declare c record; begin \
         for c in select * from cfg where src = old.k loop \
         update mt set v = 9 where k = c.dst; end loop; \
         if tg_op = 'DELETE' then return old; end if; return new; end $$",
    );
    ok(
        &mut s,
        "create trigger t before update on mt for each row execute function tb()",
    );
    // row 2 is not one the UPDATE writes
    set_up(&mut s, (1, 2, "u"));
    ok(&mut s, "update mt set v = 1 where k = 1");
    assert_eq!(rows(&mut s, "select k, v from mt order by k"), "1|1 2|9");
    // a row the statement's own WITH query changed is not the trigger's doing
    set_up(&mut s, (0, 0, "u"));
    ok(
        &mut s,
        "with w as (delete from mt where k = 2 returning k) update mt set v = 1",
    );
    assert_eq!(rows(&mut s, "select k, v from mt order by k"), "1|1 2|1");
    ok(&mut s, "drop trigger t on mt");
    ok(
        &mut s,
        "create trigger t before delete on mt for each row execute function tb()",
    );
    set_up(&mut s, (0, 0, "u"));
    ok(
        &mut s,
        "with w as (update mt set v = 5 where k = 2 returning k) delete from mt",
    );
    assert_eq!(rows(&mut s, "select count(*) from mt"), "0");
}
