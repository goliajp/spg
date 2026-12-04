//! 9.2.0 — an UPDATE that writes row by row (its target has BEFORE row
//! triggers) checks at its end what PostgreSQL 18.6 checks at the end of
//! the statement: its foreign keys both ways, their actions, and the
//! deferrable keys not deferred. Checked row by row, a key one row frees
//! and another takes over failed, and a self-referencing ON UPDATE CASCADE
//! rewrote a row the statement had yet to reach, which then failed with
//! 27000. A key that is not deferrable is still checked row by row, as
//! PostgreSQL does. Expected values are PostgreSQL 18.6's.

use std::net::TcpStream;

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

pub(crate) fn rows(s: &mut TcpStream, sql: &str) -> String {
    ok(s, sql).join(" ")
}

pub(crate) fn refused(s: &mut TcpStream, sql: &str) -> String {
    let msgs = query(s, sql);
    let e = msgs.iter().find(|m| m.ty == b'E').expect("refused");
    field(&e.body, b'C').unwrap_or_default()
}

pub(crate) fn trigger_on(s: &mut TcpStream, table: &str) {
    ok(
        s,
        &format!("create trigger b before update on {table} for each row execute function f()"),
    );
}

pub(crate) fn function(s: &mut TcpStream) {
    ok(s, "create table lg (n serial, s text)");
    ok(
        s,
        "create function f() returns trigger language plpgsql as $$ begin \
         insert into lg(s) values (tg_table_name || ' ' || old::text); return new; end $$",
    );
}

#[test]
fn a_row_by_row_update_takes_its_foreign_keys_at_the_end() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    function(&mut s);
    // the cascade from key 1 to 11 rewrites row 2 once it is written
    ok(
        &mut s,
        "create table tr (id int primary key, parent int references tr(id) on update cascade)",
    );
    ok(&mut s, "insert into tr values (1, null), (2, 1)");
    trigger_on(&mut s, "tr");
    ok(&mut s, "update tr set id = id + 10");
    assert_eq!(
        rows(&mut s, "select id, parent from tr order by id"),
        "11|NULL 12|11"
    );
    // the cascade's own UPDATE fires the trigger on the row it rewrites
    assert_eq!(
        rows(&mut s, "select s from lg order by n"),
        "tr (1,) tr (2,1) tr (12,1)"
    );
    // row 1 refers to a key row 2 takes
    ok(
        &mut s,
        "create table sr (id int primary key, parent int references sr(id))",
    );
    ok(&mut s, "insert into sr values (1, null), (2, null)");
    trigger_on(&mut s, "sr");
    ok(
        &mut s,
        "update sr set id = case id when 2 then 5 else id end, parent = case id when 1 then 5 end",
    );
    assert_eq!(
        rows(&mut s, "select id, parent from sr order by id"),
        "1|5 5|NULL"
    );
    // NO ACTION: row 2 takes over the key row 1 lets go
    ok(&mut s, "create table p (id int primary key)");
    ok(&mut s, "create table c (pid int references p(id))");
    ok(&mut s, "insert into p values (1), (2)");
    ok(&mut s, "insert into c values (1)");
    trigger_on(&mut s, "p");
    ok(
        &mut s,
        "update p set id = case id when 1 then 3 when 2 then 1 end",
    );
    assert_eq!(rows(&mut s, "select id from p order by id"), "1 3");
    // a key nobody takes over is still refused
    assert_eq!(refused(&mut s, "update p set id = id + 10"), "23503");
    assert_eq!(rows(&mut s, "select id from p order by id"), "1 3");
    // a later row's trigger reads the child as it was: the cascade comes last
    ok(&mut s, "truncate lg");
    ok(&mut s, "create table p2 (id int primary key)");
    ok(
        &mut s,
        "create table c2 (pid int references p2(id) on update cascade)",
    );
    ok(&mut s, "insert into p2 values (1), (2)");
    ok(&mut s, "insert into c2 values (1)");
    ok(
        &mut s,
        "create function g() returns trigger language plpgsql as $$ begin \
         insert into lg(s) values (old.id || ' sees ' || (select string_agg(pid::text, ',') \
         from c2)); return new; end $$",
    );
    ok(
        &mut s,
        "create trigger b before update on p2 for each row execute function g()",
    );
    ok(&mut s, "update p2 set id = id + 10");
    assert_eq!(rows(&mut s, "select pid from c2"), "11");
    assert_eq!(
        rows(&mut s, "select s from lg order by n"),
        "1 sees 1 2 sees 1"
    );
}

#[test]
fn a_row_by_row_update_checks_deferrable_keys_at_the_end() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    function(&mut s);
    ok(
        &mut s,
        "create table u (k int unique deferrable initially immediate)",
    );
    ok(
        &mut s,
        "create table ex (k int, exclude using btree (k with =) deferrable initially immediate)",
    );
    for (table, code) in [("u", "23505"), ("ex", "23P01")] {
        ok(&mut s, &format!("insert into {table} values (1), (2)"));
        trigger_on(&mut s, table);
        ok(&mut s, &format!("update {table} set k = k + 1"));
        let look = format!("select k from {table} order by k");
        assert_eq!(rows(&mut s, &look), "2 3", "{table}");
        let dup = format!("update {table} set k = 2 where k = 3");
        assert_eq!(refused(&mut s, &dup), code, "{table}");
        assert_eq!(rows(&mut s, &look), "2 3", "{table}");
    }
    // keys that are not deferrable: row by row, as PostgreSQL checks them
    ok(&mut s, "create table un (k int unique)");
    ok(
        &mut s,
        "create table exn (k int, exclude using btree (k with =))",
    );
    for (table, code) in [("un", "23505"), ("exn", "23P01")] {
        ok(&mut s, &format!("insert into {table} values (1), (2)"));
        trigger_on(&mut s, table);
        let up = format!("update {table} set k = k + 1");
        assert_eq!(refused(&mut s, &up), code, "{table}");
        let look = format!("select k from {table} order by k");
        assert_eq!(rows(&mut s, &look), "1 2", "{table}");
    }
}
