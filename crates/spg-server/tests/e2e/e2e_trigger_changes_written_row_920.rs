//! 9.2.0 — a plain UPDATE or DELETE with BEFORE row triggers writes one
//! row at a time, as PostgreSQL 18.6 does: a later row's trigger reads the
//! rows the statement already wrote, and may update or delete one of them.
//! Such a statement failed with 27000, and before that left a deleted row
//! alive or two versions of one key. Expected values are PostgreSQL 18.6's.

use std::net::TcpStream;

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

fn rows(s: &mut TcpStream, sql: &str) -> String {
    ok(s, sql).join(" ")
}

/// `(src, dst, op)`: the trigger on row `src` updates (`u`) or deletes row `dst`.
fn set_up(s: &mut TcpStream, change: (i32, i32, &str)) {
    ok(s, "truncate mt");
    ok(s, "truncate lg restart identity");
    ok(s, "truncate cfg");
    ok(s, "insert into mt values (1, 0), (2, 0)");
    let (src, dst, op) = change;
    ok(s, &format!("insert into cfg values ({src}, {dst}, '{op}')"));
}

fn tables(s: &mut TcpStream) {
    ok(s, "create table mt (k int primary key, v int)");
    ok(s, "create table cfg (src int, dst int, op text)");
    ok(s, "create table lg (n serial, s text)");
    // each firing logs what it reads of the target
    ok(
        s,
        "create function tb() returns trigger language plpgsql as $$ declare c record; x text; \
         begin select string_agg(k || ':' || v, ',' order by k) into x from mt; \
         insert into lg(s) values (tg_op || ' ' || old.k || ' sees ' || coalesce(x, '-')); \
         for c in select * from cfg where src = old.k loop \
         if c.op = 'u' then update mt set v = 9 where k = c.dst; \
         else delete from mt where k = c.dst; end if; end loop; \
         if tg_op = 'DELETE' then return old; end if; return new; end $$",
    );
    ok(
        s,
        "create function ta() returns trigger language plpgsql as $$ begin \
         insert into lg(s) values ('after ' || tg_op || ' ' || old.k || ' ' || old.v || '->' \
         || coalesce(new.v::text, '-')); return null; end $$",
    );
}

#[test]
fn a_later_rows_trigger_changes_a_row_the_update_wrote() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    tables(&mut s);
    ok(
        &mut s,
        "create trigger t before update on mt for each row execute function tb()",
    );
    // row 2's trigger reads row 1 as written, then updates it: its UPDATE
    // fires row 1's trigger again
    set_up(&mut s, (2, 1, "u"));
    let got = rows(&mut s, "update mt set v = 1 returning k, v");
    assert_eq!(got, "1|1 2|1");
    assert_eq!(rows(&mut s, "select k, v from mt order by k"), "1|9 2|1");
    assert_eq!(
        rows(&mut s, "select s from lg order by n"),
        "UPDATE 1 sees 1:0,2:0 UPDATE 2 sees 1:1,2:0 UPDATE 1 sees 1:1,2:0"
    );
    // row 2's trigger deletes row 1
    set_up(&mut s, (2, 1, "d"));
    let got = rows(&mut s, "update mt set v = 1 returning k, v");
    assert_eq!(got, "1|1 2|1");
    assert_eq!(rows(&mut s, "select k, v from mt order by k"), "2|1");
    assert_eq!(
        rows(&mut s, "select s from lg order by n"),
        "UPDATE 1 sees 1:0,2:0 UPDATE 2 sees 1:1,2:0"
    );
    // the AFTER triggers of the trigger's UPDATE run when it ends, the
    // statement's once it has written every row
    ok(
        &mut s,
        "create trigger z after update on mt for each row execute function ta()",
    );
    set_up(&mut s, (2, 1, "u"));
    ok(&mut s, "update mt set v = 1");
    assert_eq!(rows(&mut s, "select k, v from mt order by k"), "1|9 2|1");
    assert_eq!(
        rows(&mut s, "select s from lg order by n"),
        "UPDATE 1 sees 1:0,2:0 UPDATE 2 sees 1:1,2:0 UPDATE 1 sees 1:1,2:0 \
         after UPDATE 1 1->9 after UPDATE 1 0->1 after UPDATE 2 0->1"
    );
    ok(&mut s, "drop trigger z on mt");
    // and in a transaction block, rolled back to a savepoint
    set_up(&mut s, (2, 1, "u"));
    ok(&mut s, "begin");
    ok(&mut s, "savepoint s");
    ok(&mut s, "update mt set v = 1");
    assert_eq!(rows(&mut s, "select k, v from mt order by k"), "1|9 2|1");
    ok(&mut s, "rollback to s");
    assert_eq!(rows(&mut s, "select k, v from mt order by k"), "1|0 2|0");
    ok(&mut s, "commit");
}

#[test]
fn a_later_rows_trigger_changes_a_row_the_delete_removed() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    tables(&mut s);
    ok(
        &mut s,
        "create trigger t before delete on mt for each row execute function tb()",
    );
    ok(
        &mut s,
        "create trigger z after delete on mt for each row execute function ta()",
    );
    // row 1 is gone by the time row 2's trigger deletes or updates it
    for op in ["d", "u"] {
        set_up(&mut s, (2, 1, op));
        let got = rows(&mut s, "delete from mt returning k, v");
        assert_eq!(got, "1|0 2|0", "{op}");
        assert_eq!(rows(&mut s, "select count(*) from mt"), "0", "{op}");
        assert_eq!(
            rows(&mut s, "select s from lg order by n"),
            "DELETE 1 sees 1:0,2:0 DELETE 2 sees 2:0 after DELETE 1 0->- after DELETE 2 0->-",
            "{op}"
        );
    }
    // a trigger updating its own row fails the DELETE in its words
    set_up(&mut s, (1, 1, "u"));
    let msgs = query(&mut s, "delete from mt");
    let e = msgs.iter().find(|m| m.ty == b'E').expect("refused");
    assert_eq!(field(&e.body, b'C').as_deref(), Some("27000"));
    assert_eq!(
        field(&e.body, b'M').as_deref(),
        Some(
            "tuple to be deleted was already modified by an operation triggered by the current \
             command"
        )
    );
    assert_eq!(rows(&mut s, "select k, v from mt order by k"), "1|0 2|0");
}
