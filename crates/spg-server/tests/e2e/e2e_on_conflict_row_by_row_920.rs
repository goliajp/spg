//! 9.2.0 — a multi-row `INSERT … ON CONFLICT` whose target has BEFORE row
//! triggers decides insert or update one row at a time, as PostgreSQL 18.6
//! does: a row's triggers see the rows written before it, and fire before
//! the next row's. SPG inserted every row first and then updated the
//! conflicting ones, so the triggers counted the wrong rows and fired in
//! another order, and a trigger's own `SELECT … INTO` from the target
//! failed with 0A000. Expected values are PostgreSQL 18.6's.

use std::net::TcpStream;

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

fn rows(s: &mut TcpStream, sql: &str) -> String {
    ok(s, sql).join(" ")
}

fn refused(s: &mut TcpStream, sql: &str) -> (String, String) {
    let msgs = query(s, sql);
    let e = msgs.iter().find(|m| m.ty == b'E').expect("refused");
    let code = field(&e.body, b'C').unwrap_or_default();
    (code, field(&e.body, b'M').unwrap_or_default())
}

const TWICE: &str = "ON CONFLICT DO UPDATE command cannot affect row a second time";

#[test]
fn triggers_see_the_rows_written_before_their_own() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    let s = &mut s;
    ok(s, "create table w (id int primary key, v int)");
    ok(s, "create table wl (n serial, ev text)");
    for (name, tag, op) in [("wb", "b", "insert"), ("wu", "upd", "update")] {
        ok(
            s,
            &format!(
                "create function {name}() returns trigger language plpgsql as $$ begin \
                 insert into wl(ev) select '{tag}' || new.id || ':' || (select count(*) from w); \
                 return new; end $$"
            ),
        );
        ok(
            s,
            &format!(
                "create trigger {name} before {op} on w for each row execute function {name}()"
            ),
        );
    }
    ok(
        s,
        "create function wa() returns trigger language plpgsql as $$ begin \
         insert into wl(ev) values ('after ' || tg_op || ' ' || new.id); return null; end $$",
    );
    ok(
        s,
        "create trigger wai after insert on w for each row execute function wa()",
    );
    ok(
        s,
        "create trigger wau after update on w for each row execute function wa()",
    );
    ok(s, "insert into w values (1, 1), (2, 2)");
    ok(s, "truncate wl restart identity");
    let got = rows(
        s,
        "insert into w values (3, 3), (1, 10), (4, 4) on conflict (id) \
         do update set v = excluded.v returning id, v, (xmax <> 0)",
    );
    assert_eq!(got, "3|3|f 1|10|t 4|4|f");
    assert_eq!(
        rows(s, "select ev from wl order by n"),
        "b3:2 b1:3 upd1:3 b4:3 after INSERT 3 after UPDATE 1 after INSERT 4"
    );
    assert_eq!(rows(s, "select * from w order by id"), "1|10 2|2 3|3 4|4");

    // a trigger reading the target straight into a variable
    ok(s, "create table u (id int primary key, v int, seen int)");
    ok(
        s,
        "create function us() returns trigger language plpgsql as $$ declare n int; begin \
         select count(*) into n from u; new.seen := n; return new; end $$",
    );
    ok(
        s,
        "create trigger us before insert on u for each row execute function us()",
    );
    ok(
        s,
        "insert into u(id, v) values (1, 1), (2, 2) on conflict (id) do update set v = excluded.v",
    );
    ok(
        s,
        "insert into u(id, v) values (2, 20), (3, 3), (4, 4) on conflict (id) do nothing",
    );
    assert_eq!(
        rows(s, "select * from u order by id"),
        "1|1|0 2|2|1 3|3|2 4|4|3"
    );
}

#[test]
fn a_row_the_statement_wrote_is_not_updated_again() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    let s = &mut s;
    ok(s, "create table c (k int primary key, v int)");
    ok(s, "create table cfg (src int, op text)");
    // row `src`'s trigger updates key 2, or inserts it
    ok(
        s,
        "create function cb() returns trigger language plpgsql as $$ declare o text; begin \
         select op into o from cfg where src = new.k; \
         if o = 'u' then update c set v = v + 100 where k = 2; \
         elsif o = 'i' then insert into c values (2, 50); end if; return new; end $$",
    );
    ok(
        s,
        "create trigger cb before insert on c for each row execute function cb()",
    );
    let upsert = "insert into c values (1, 1), (2, 2) on conflict (k) \
                  do update set v = c.v + excluded.v";
    for (op, before) in [("u", "2|0"), ("i", "")] {
        ok(s, "truncate c");
        ok(s, "truncate cfg");
        ok(s, &format!("insert into cfg values (1, '{op}')"));
        if op == "u" {
            ok(s, "insert into c values (2, 0)");
        }
        assert_eq!(refused(s, upsert), ("21000".into(), TWICE.into()), "{op}");
        assert_eq!(rows(s, "select * from c order by k"), before, "{op}");
    }
    ok(s, "truncate cfg");
    ok(s, "truncate c");
    let twice = "insert into c values (5, 2), (5, 3) on conflict (k) do update set v = excluded.v";
    assert_eq!(refused(s, twice), ("21000".into(), TWICE.into()));
    ok(
        s,
        "insert into c values (7, 1), (7, 2) on conflict (k) do nothing",
    );
    assert_eq!(rows(s, "select * from c order by k"), "7|1");

    // a BEFORE UPDATE trigger that updates the row it is about to change
    ok(s, "create table e (k int primary key, v int)");
    ok(
        s,
        "create function eb() returns trigger language plpgsql as $$ begin \
         update e set v = -1 where k = new.k; return new; end $$",
    );
    ok(
        s,
        "create trigger eb before update on e for each row when (new.v >= 0) \
         execute function eb()",
    );
    ok(s, "insert into e values (1, 0)");
    let (code, msg) = refused(
        s,
        "insert into e values (1, 1), (2, 2) on conflict (k) do update set v = excluded.v",
    );
    assert_eq!(code, "27000");
    assert!(
        msg.starts_with("tuple to be updated was already modified"),
        "{msg}"
    );
    assert_eq!(rows(s, "select * from e order by k"), "1|0");
}

#[test]
fn keys_are_checked_once_every_row_is_written() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    let s = &mut s;
    ok(
        s,
        "create function keep() returns trigger language plpgsql as $$ begin return new; end $$",
    );
    // row 1 refers to a key row 2 brings, inserted and updated
    ok(
        s,
        "create table f (k int primary key, p int references f, v int)",
    );
    ok(
        s,
        "create trigger f before insert on f for each row execute function keep()",
    );
    ok(
        s,
        "insert into f values (1, 2, 0), (2, null, 0) on conflict (k) do update set v = excluded.v",
    );
    ok(
        s,
        "insert into f values (1, 3, 9), (3, null, 9) on conflict (k) \
         do update set p = excluded.p, v = excluded.v",
    );
    assert_eq!(
        rows(s, "select * from f order by k"),
        "1|3|9 2|NULL|0 3|NULL|9"
    );
    // a deferrable unique key broken on the way and mended by the next row
    ok(
        s,
        "create table d (k int primary key, u int unique deferrable initially immediate)",
    );
    ok(
        s,
        "create trigger d before update on d for each row execute function keep()",
    );
    ok(s, "insert into d values (1, 1), (2, 2)");
    ok(
        s,
        "insert into d values (1, 0), (2, 0) on conflict (k) do update set u = d.u + 1",
    );
    assert_eq!(rows(s, "select * from d order by k"), "1|2 2|3");
}

/// PG meets the row the statement wrote before it weighs the update's
/// WHERE or computes its SET, so neither can turn 21000 into a skip or
/// into another error.
#[test]
fn a_row_the_statement_wrote_is_refused_before_where_and_set() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    let s = &mut s;
    ok(
        s,
        "create function keep() returns trigger language plpgsql as $$ begin return new; end $$",
    );
    for t in ["m", "b"] {
        ok(s, &format!("create table {t} (k int primary key, v int)"));
    }
    ok(
        s,
        "create trigger m before insert on m for each row execute function keep()",
    );
    for t in ["m", "b"] {
        for set in [
            "v = excluded.v where false",
            "v = excluded.v where excluded.v > 5",
            "v = excluded.v / (excluded.v - 2)",
        ] {
            let sql = format!(
                "insert into {t} values (1, 1), (1, 2) on conflict (k) do update set {set}"
            );
            assert_eq!(refused(s, &sql), ("21000".into(), TWICE.into()), "{sql}");
            assert_eq!(rows(s, &format!("select * from {t}")), "", "{sql}");
        }
    }
    // a row that was there before the statement is still skipped
    ok(s, "insert into m values (3, 3)");
    let got = rows(
        s,
        "insert into m values (3, 4), (4, 4) on conflict (k) \
         do update set v = excluded.v where false returning k, v",
    );
    assert_eq!(got, "4|4");
    let (code, _) = refused(
        s,
        "insert into m values (3, 2) on conflict (k) do update set v = excluded.v / (excluded.v - 2)",
    );
    assert_eq!(code, "22012");
    assert_eq!(rows(s, "select * from m order by k"), "3|3 4|4");
}

/// One row goes through the same steps: a BEFORE UPDATE trigger that
/// changes the row its upsert is about to update fails the statement
/// (27000) and leaves one version of the row, as on PG.
#[test]
fn a_single_row_upsert_refuses_a_trigger_that_moved_its_row() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    let s = &mut s;
    ok(s, "create table e (k int primary key, v int)");
    ok(
        s,
        "create function eb() returns trigger language plpgsql as $$ begin \
         update e set v = -1 where k = new.k; return new; end $$",
    );
    ok(
        s,
        "create trigger eb before update on e for each row when (new.v >= 0) \
         execute function eb()",
    );
    ok(s, "insert into e values (1, 0)");
    for sql in [
        "insert into e values (1, 1) on conflict (k) do update set v = excluded.v",
        "insert into e values (1, 2) on conflict (k) do update set v = excluded.v returning k, v",
    ] {
        let (code, msg) = refused(s, sql);
        assert_eq!(code, "27000", "{sql}");
        assert!(
            msg.starts_with("tuple to be updated was already modified"),
            "{msg}"
        );
        assert_eq!(rows(s, "select * from e"), "1|0", "{sql}");
    }
    // a single row whose triggers only read the table
    ok(s, "create table n (k int primary key, v int, c int)");
    ok(
        s,
        "create function nb() returns trigger language plpgsql as $$ begin \
         new.c := (select count(*) from n); return new; end $$",
    );
    ok(
        s,
        "create trigger nb before insert or update on n for each row execute function nb()",
    );
    let upsert = "on conflict (k) do update set v = excluded.v returning *";
    assert_eq!(
        rows(s, &format!("insert into n values (1, 1, null) {upsert}")),
        "1|1|0"
    );
    assert_eq!(
        rows(s, &format!("insert into n values (1, 2, null) {upsert}")),
        "1|2|1"
    );
    assert_eq!(
        rows(
            s,
            "insert into n values (1, 3, null) on conflict (k) do nothing returning *"
        ),
        ""
    );
    assert_eq!(rows(s, "select * from n"), "1|2|1");
}
