//! A domain's CHECK calls user functions, as PostgreSQL 18.6 does: the
//! domain could not take a value at all. Expected values are PostgreSQL
//! 18.6's.

use crate::e2e_drop_column_920::{err, one, start};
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
fn a_domain_check_calls_user_functions() {
    let (_guard, mut s) = session(&[
        "create schema s",
        "create function s.pos(int) returns boolean language sql immutable as 'select $1 > 0'",
        "create function pos2(int) returns boolean language sql immutable as 'select $1 > 0'",
        "create domain public.posint as int check (s.pos(value))",
        "create domain public.posint2 as int check (pos2(value))",
        "create table public.g (p posint, q posint2)",
    ]);
    assert_eq!(one(&mut s, "select 1::posint, 2::posint2"), "1|2");
    ok(&mut s, "insert into public.g values (1, 2)");
    let e = err(&mut s, "insert into public.g values (-1, 2)");
    assert!(
        e.starts_with("23514 value for domain posint violates check constraint"),
        "{e}"
    );
    let e = err(&mut s, "select (-2)::posint2");
    assert!(
        e.starts_with("23514 value for domain posint2 violates check constraint"),
        "{e}"
    );
}
