//! A SQL function whose body's subqueries read its parameters, as `$n` or
//! by name, is called as PostgreSQL 18.6 calls it: in a query, a CHECK
//! constraint and a trigger's WHEN condition. Every call failed with
//! "parameter $1 referenced but only 0 bound". Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

fn run(sqls: &[&str], query: &str) -> String {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in sqls {
        ok(&mut s, sql);
    }
    one(&mut s, query)
}

#[test]
fn a_subquery_in_a_function_body_reads_its_parameters() {
    let got = run(
        &[
            "create table allow (v int, w text)",
            "insert into allow values (2, 'two'), (4, 'four')",
            "create function f1(int) returns boolean language sql stable as 'select exists (select 1 from allow where v = $1)'",
            "create function f2(k int) returns boolean language sql stable as 'select exists (select 1 from allow where v = k)'",
            "create function f3(int, int) returns bigint language sql stable as 'select (select count(*) from allow where v between $1 and $2)'",
            "create function f4(int) returns text language sql stable as 'select w from allow where v = $1'",
            "create function f5(k int) returns boolean language plpgsql stable as $$ begin return exists (select 1 from allow where v = k); end $$",
            "create function f6(int) returns int language sql stable as 'select $1 + coalesce((select max(v) from allow where v < $1), 0)'",
        ],
        "select f1(2), f1(3), f2(4), f2(5), f3(1, 3), f3(1, 9), f4(4), f5(2), f5(3), f6(5), f6(1)",
    );
    assert_eq!(got, "t|f|t|f|1|2|four|t|f|9|1");
}

#[test]
fn a_trigger_condition_calls_a_function_reading_a_table() {
    let got = run(
        &[
            "create table public.allow (v int)",
            "insert into public.allow values (2), (4)",
            "create function public.ok(int) returns boolean language sql stable as 'select exists (select 1 from public.allow where v = $1)'",
            "create table public.t (x int)",
            "create table public.log (msg text)",
            "create function public.lg() returns trigger language plpgsql as $$ begin insert into public.log values (tg_op || ' ' || coalesce(new.x, old.x)); return coalesce(new, old); end $$",
            "create trigger ti after insert on public.t for each row when (ok(new.x)) execute function public.lg()",
            "create trigger tu after update on public.t for each row when (ok(new.x)) execute function public.lg()",
            "create trigger td after delete on public.t for each row when (ok(old.x)) execute function public.lg()",
            "create trigger bi before insert on public.t for each row when (ok(new.x)) execute function public.lg()",
            "insert into public.t values (1), (2), (3)",
            "update public.t set x = x + 1",
            "delete from public.t",
        ],
        "select string_agg(msg, ',' order by msg) from public.log",
    );
    assert_eq!(got, "DELETE 2,DELETE 4,INSERT 2,INSERT 2,UPDATE 2,UPDATE 4");
}
