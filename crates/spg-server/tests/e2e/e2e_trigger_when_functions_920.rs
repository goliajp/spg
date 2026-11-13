//! A trigger's WHEN condition calls user functions, schema-qualified or
//! found on the path, as PostgreSQL 18.6 calls them; it failed every
//! statement the trigger fired on. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};
use std::net::TcpStream;

fn session(setup: &[&str]) -> (crate::common::ChildGuard, TcpStream) {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in setup {
        ok(&mut s, sql);
    }
    (crate::common::ChildGuard(child), s)
}

#[test]
fn a_when_condition_calls_user_functions() {
    let (_guard, mut s) = session(&[
        "create schema s",
        "create function s.pos(int) returns boolean language sql immutable as 'select $1 > 0'",
        "create function public.pos2(int) returns boolean language sql immutable as 'select $1 > 0'",
        "create table public.t (x int)",
        "create table public.log (msg text)",
        "create function public.lg() returns trigger language plpgsql as $$ begin insert into public.log values (tg_name || ' ' || new.x); return new; end $$",
        "create trigger tg1 after insert on public.t for each row when (s.pos(new.x)) execute function public.lg()",
        "create trigger tg2 after insert on public.t for each row when (pos2(new.x)) execute function public.lg()",
    ]);
    ok(&mut s, "insert into public.t values (1), (-1)");
    ok(&mut s, "update public.t set x = x");
    assert_eq!(
        one(
            &mut s,
            "select string_agg(msg, ',' order by msg) from public.log"
        ),
        "tg1 1,tg2 1"
    );
}

#[test]
fn a_when_condition_calls_user_functions_for_every_event() {
    let (_guard, mut s) = session(&[
        "create schema s",
        "create function s.pos(int) returns boolean language sql immutable as 'select $1 > 0'",
        "create table public.t (x int)",
        "create table public.log (msg text)",
        "create function public.lg() returns trigger language plpgsql as $$ begin \
         insert into public.log values (tg_name || ' ' || coalesce(new.x, old.x)); \
         return coalesce(new, old); end $$",
        "create trigger bi before insert on public.t for each row when (s.pos(new.x)) \
         execute function public.lg()",
        "create trigger au after update on public.t for each row when (s.pos(new.x)) \
         execute function public.lg()",
        "create trigger ad after delete on public.t for each row when (s.pos(old.x)) \
         execute function public.lg()",
        "insert into public.t values (1), (-1)",
        "update public.t set x = x + 1",
        "delete from public.t",
    ]);
    assert_eq!(
        one(
            &mut s,
            "select string_agg(msg, ',' order by msg) from public.log"
        ),
        "ad 2,au 2,bi 1"
    );
}
