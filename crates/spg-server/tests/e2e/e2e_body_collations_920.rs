//! 9.2.0 — a SQL-standard body (`BEGIN ATOMIC … END`) binds the user
//! collations its INSERT, UPDATE and DELETE name in their WITH queries and
//! in the subqueries of UPDATE … FROM and DELETE … USING, as PostgreSQL
//! 18.6 does: the call under a path that does not reach the collation, and
//! after its schema is renamed, uses the same one. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

const FIRST: &str = "order by x collate c limit 1";
const ABOVE: &str = "where x collate c > 'B'";

/// Each procedure's body and what `r` holds after it runs on `a,B,C`.
fn procedures() -> [(&'static str, String, &'static str); 9] {
    [
        (
            "p1",
            format!(
                "with w as (select x from public.t {FIRST}) insert into public.r select x from w"
            ),
            "B,C,a,a",
        ),
        (
            "p2",
            format!(
                "with w as (select x from public.t {ABOVE}) insert into public.r select x from w"
            ),
            "B,C,C,a",
        ),
        (
            "p3",
            format!("update public.r set k = d.x from (select x from public.t {FIRST}) d"),
            "a,a,a",
        ),
        (
            "p4",
            format!(
                "update public.r set k = d.x from (select x from public.t {ABOVE} order by x limit 1) d"
            ),
            "C,C,C",
        ),
        (
            "p5",
            format!(
                "delete from public.r using (select x from public.t {ABOVE}) d where r.k = d.x"
            ),
            "B,a",
        ),
        (
            "p6",
            format!(
                "with w as (select x from public.t {FIRST}) update public.r set k = (select x from w)"
            ),
            "a,a,a",
        ),
        (
            "p7",
            format!(
                "with w as (select x from public.t {ABOVE}) delete from public.r where k in (select x from w)"
            ),
            "B,a",
        ),
        (
            "p8",
            format!("insert into public.r select x from (select x from public.t {FIRST}) d"),
            "B,C,a,a",
        ),
        (
            "p9",
            format!(
                "delete from public.r using (select x from public.t {FIRST}) d where r.k = d.x"
            ),
            "B,C",
        ),
    ]
}

fn calls(s: &mut std::net::TcpStream) {
    for (name, _, after) in procedures() {
        check(
            s,
            &[
                ("delete from public.r", ""),
                ("insert into public.r values ('a'), ('B'), ('C')", ""),
                (&format!("call public.{name}()"), ""),
                (
                    "select string_agg(k, ',' order by k collate \"C\") from public.r",
                    after,
                ),
            ],
        );
    }
}

#[test]
fn a_standard_body_binds_collations_in_its_with_queries_and_from_lists() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create schema s", ""),
            ("create collation s.c (provider = icu, locale = 'und')", ""),
            ("create table public.t (x text)", ""),
            ("insert into public.t values ('B'), ('a'), ('C'), ('b')", ""),
            ("create table public.r (k text)", ""),
            ("set search_path = s, public", ""),
        ],
    );
    for (name, body, _) in procedures() {
        let made =
            format!("create procedure public.{name}() language sql begin atomic {body}; end");
        check(&mut s, &[(&made, "")]);
    }
    calls(&mut s);
    check(&mut s, &[("set search_path = public", "")]);
    calls(&mut s);
    check(&mut s, &[("alter schema s rename to s2", "")]);
    calls(&mut s);
}
