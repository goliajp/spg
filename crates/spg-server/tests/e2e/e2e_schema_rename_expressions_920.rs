//! What the catalog keeps as expression text names functions and types as
//! written, and follows `ALTER SCHEMA … RENAME TO`: CHECK constraints,
//! index keys, trigger and rule conditions, rule commands, row security
//! policies, generated columns, column defaults and domain constraints, as
//! PostgreSQL 18.6 keeps them by OID. A policy calling a schema-qualified
//! function hid every row from a role it applied to. Expected values are
//! PostgreSQL 18.6's.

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
fn a_policy_names_its_functions_as_written() {
    let (_guard, mut s) = session(&[
        "create schema s",
        "create function s.pos(int) returns boolean language sql immutable as 'select $1 > 0'",
        "create table public.t2 (x int)",
        "insert into public.t2 values (1), (-1), (2)",
        "alter table public.t2 enable row level security",
        "create policy p on public.t2 using (s.pos(x))",
        "create role rr",
        "grant usage on schema s to rr",
        "grant select on public.t2 to rr",
        "grant execute on function s.pos(int) to rr",
    ]);
    let q = "select pg_get_expr(polqual, polrelid) from pg_policy where polname = 'p'";
    assert_eq!(one(&mut s, q), "s.pos(x)");
    ok(&mut s, "set role rr");
    let rows = "select string_agg(x::text, ',' order by x) from public.t2";
    assert_eq!(one(&mut s, rows), "1,2");
}

#[test]
fn a_renamed_schema_is_followed_by_the_expressions_naming_it() {
    let (_guard, mut s) = session(&[
        "create schema s",
        "create function s.pos(int) returns boolean language sql immutable as 'select $1 > 0'",
        "create function s.dbl(int) returns int language sql immutable as 'select $1 * 2'",
        "create table public.t (x int check (s.pos(x)))",
        "create index ti on public.t (s.dbl(x))",
        "create table public.log (msg text)",
        "create function public.lg() returns trigger language plpgsql as $$ begin insert into public.log values ('fired ' || new.x); return new; end $$",
        "create trigger tg after insert on public.t for each row when (s.pos(new.x)) execute function public.lg()",
        "alter table public.t enable row level security",
        "create policy p on public.t using (s.pos(x))",
        "create policy pw on public.t for insert with check (s.pos(x))",
    ]);
    ok(&mut s, "alter schema s rename to s2");
    ok(&mut s, "insert into public.t values (3)");
    for (sql, want) in [
        (
            "select pg_get_constraintdef(oid) from pg_constraint \
             where conrelid = 'public.t'::regclass and contype = 'c'",
            "CHECK (s2.pos(x))",
        ),
        (
            "select pg_get_indexdef('ti'::regclass)",
            "CREATE INDEX ti ON public.t USING btree (s2.dbl(x))",
        ),
        (
            "select pg_get_triggerdef(oid) from pg_trigger where tgname = 'tg'",
            "CREATE TRIGGER tg AFTER INSERT ON public.t FOR EACH ROW WHEN (s2.pos(new.x)) \
             EXECUTE FUNCTION lg()",
        ),
        (
            "select pg_get_expr(polqual, polrelid) from pg_policy where polname = 'p'",
            "s2.pos(x)",
        ),
        (
            "select pg_get_expr(polwithcheck, polrelid) from pg_policy where polname = 'pw'",
            "s2.pos(x)",
        ),
        ("select count(*) from public.log", "1"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    let e = err(&mut s, "insert into public.t values (-1)");
    assert!(
        e.starts_with("23514 new row for relation \"t\" violates check constraint"),
        "{e}"
    );
}

#[test]
fn a_renamed_schema_is_followed_by_defaults_domains_and_rules() {
    let (_guard, mut s) = session(&[
        "create schema s",
        "create function s.pos(int) returns boolean language sql immutable as 'select $1 > 0'",
        "create function s.dbl(int) returns int language sql immutable as 'select $1 * 2'",
        "create table s.log (msg text)",
        "create domain public.posint as int check (s.pos(value))",
        "create table public.g (x int, y int generated always as (s.dbl(x)) stored, z int default s.dbl(5), p posint)",
        "create table public.r (x int)",
        "create rule rr as on insert to public.r where s.pos(new.x) do also insert into s.log values ('rule ' || new.x)",
    ]);
    ok(&mut s, "alter schema s rename to s2");
    ok(&mut s, "insert into public.g (x, p) values (3, 1)");
    assert_eq!(one(&mut s, "select x, y, z, p from public.g"), "3|6|10|1");
    ok(&mut s, "insert into public.r values (4), (-4)");
    assert_eq!(
        one(&mut s, "select string_agg(msg, ',') from s2.log"),
        "rule 4"
    );
    let q = "select string_agg(pg_get_expr(adbin, adrelid), ',' order by adnum) from pg_attrdef \
             where adrelid = 'public.g'::regclass";
    assert_eq!(one(&mut s, q), "s2.dbl(x),s2.dbl(5)");
    let q = "select pg_get_constraintdef(oid) from pg_constraint where contypid = 'public.posint'::regtype";
    assert_eq!(one(&mut s, q), "CHECK (s2.pos(VALUE))");
    let e = err(&mut s, "insert into public.g (x, p) values (1, -1)");
    assert!(
        e.starts_with("23514 value for domain posint violates check constraint"),
        "{e}"
    );
}

#[test]
fn a_renamed_schema_is_followed_by_partial_indexes_and_domain_defaults() {
    let (_guard, mut s) = session(&[
        "create schema s",
        "create function s.pos(int) returns boolean language sql immutable as 'select $1 > 0'",
        "create function s.dbl(int) returns int language sql immutable as 'select $1 * 2'",
        "create table public.t (x int)",
        "create index tp on public.t (x) where s.pos(x)",
        "create domain public.d2 as int default s.dbl(1)",
        "alter schema s rename to s2",
        "create table public.u (v d2)",
        "insert into public.t values (5), (-5)",
        "insert into public.u default values",
    ]);
    assert_eq!(
        one(&mut s, "select pg_get_indexdef('tp'::regclass)"),
        "CREATE INDEX tp ON public.t USING btree (x) WHERE s2.pos(x)"
    );
    assert_eq!(one(&mut s, "select v from public.u"), "2");
}
