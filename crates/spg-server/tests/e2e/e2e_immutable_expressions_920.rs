//! 9.2.0 — a stored generated column, an index expression and an index
//! predicate hold only what PostgreSQL 18.6 takes as IMMUTABLE, judged as
//! it judges them: an SQL function simple enough to inline by its body, an
//! operator or a cast by whether it reads the session's time zone or date
//! style. SPG took `now()`, `random()` and unmarked PL/pgSQL functions in
//! all three, and a generated column that called a user function failed
//! every INSERT with `function fv(integer) does not exist`.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

const FUNCTIONS: &[&str] = &[
    "create function fv(x int) returns int language sql as 'select x + 1'",
    "create function fi(x int) returns int language sql immutable as 'select x + 1'",
    "create function fst(x int) returns int language sql stable as 'select $1 + 1'",
    "create function fpi(x int) returns int language plpgsql immutable as \
     $$ declare y int; begin y := x; return y * 2; end $$",
    "create function pv(x int) returns int language plpgsql as $$ begin return x; end $$",
    "create function sn(x int) returns float8 language sql as 'select random() + x'",
    "create function ssd(x int) returns int language sql security definer as 'select x + 1'",
    "create function sret(x int) returns int language sql begin atomic select x + 1; end",
    "create function rnd() returns float8 language sql immutable as 'select random()'",
];

fn refused(s: &mut std::net::TcpStream, sql: &str, message: &str) {
    assert_eq!(err_detail(s, sql).0, format!("42P17 {message}"), "{sql}");
}

#[test]
fn a_generated_column_holds_only_what_is_immutable() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in FUNCTIONS {
        ok(&mut s, sql);
    }
    for sql in [
        "create table g (n int, a int generated always as (fv(n)) stored, \
         b int generated always as (fst(n)) stored, c int generated always as (fpi(n)) stored, \
         d int generated always as (sret(n)) stored, e text generated always as (n::text || 'x') stored)",
        "insert into g (n) values (3)",
        "update g set n = 4",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(ok(&mut s, "select * from g"), ["4|5|5|8|5|4x"]);
    ok(
        &mut s,
        "alter table g add column f int generated always as (fi(n) * 10) stored",
    );
    ok(
        &mut s,
        "alter table g alter column a set expression as (fi(n) + 100)",
    );
    assert_eq!(ok(&mut s, "select * from g"), ["4|105|5|8|5|4x|50"]);
    // marked IMMUTABLE, it is taken at its word
    ok(
        &mut s,
        "create table b7 (n int, m float8 generated always as (rnd()) stored)",
    );
    let not = "generation expression is not immutable";
    for sql in [
        "create table b1 (n int, m int generated always as (pv(n)) stored)",
        "create table b2 (n int, m float8 generated always as (sn(n)) stored)",
        "create table b3 (n int, m int generated always as (ssd(n)) stored)",
        "create table b4 (n int, t timestamptz generated always as (now()) stored)",
        "create table b5 (n int, d date, m text generated always as (d::text) stored)",
        "create table b6 (n int, t timestamptz, \
         u timestamptz generated always as (t + interval '1 day') stored)",
        "alter table g add column x int generated always as (pv(n)) stored",
        "alter table g alter column a set expression as (pv(n))",
    ] {
        refused(&mut s, sql, not);
    }
    assert_eq!(
        err_detail(&mut s, "alter table g alter column n set expression as (n)").0,
        "55000 column \"n\" of relation \"g\" is not a generated column"
    );
    assert_eq!(ok(&mut s, "select * from g"), ["4|105|5|8|5|4x|50"]);
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn an_index_holds_only_what_is_immutable() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in FUNCTIONS {
        ok(&mut s, sql);
    }
    for sql in [
        "create table j (n int, d date, t timestamptz, s text, tm time, ia int[])",
        "create function ov(x int) returns int language plpgsql immutable as \
         $$ begin return x; end $$",
        "create function ov(x text) returns int language plpgsql as $$ begin return 1; end $$",
        "insert into j values (1, '2020-01-01', '2020-01-01 00:00+00', 'a')",
        "create index on j (fv(n))",
        "create index on j (fst(n))",
        "create index on j ((n::text))",
        "create index on j ((s || n))",
        "create index on j ((d + 1))",
        "create index on j (('2020-01-01'::date + n))",
        "create index on j ((length(s)))",
        "create index on j (n) where fv(n) > 0",
        "create index on j (n, (sret(n)))",
        "create index on j ((date_part('year', d)))",
        "create index on j ((to_tsvector('simple', s)))",
        "create index on j ((tm::text))",
        "create index on j (ov(n))",
    ] {
        ok(&mut s, sql);
    }
    let expression = "functions in index expression must be marked IMMUTABLE";
    for sql in [
        "create index on j (pv(n))",
        "create index on j ((d::timestamptz))",
        "create index on j ((t::date))",
        "create index on j ((s::date))",
        "create index on j ((d::text))",
        "create index on j ((d < t))",
        "create index on j ((t + interval '1 day'))",
        "create index on j ((t - interval '1 day'))",
        "create index on j ((s::int[]))",
        "create index on j ((ia::text))",
        "create index on j (ov(s))",
        "create index on j ((current_date + n))",
        "create index on j ((case when n > 0 then pv(n) end))",
        "create index on j ((to_char(d, 'YYYY')))",
        "create index on j ((date_part('year', t)))",
        "create index on j ((s::regclass))",
        "create index on j ((s || d))",
        "create index on j ((to_tsvector(s)))",
        "create index on j (n, (ssd(n)))",
    ] {
        refused(&mut s, sql, expression);
    }
    // an SQL function is inlined only when its body is one SELECT of one
    // value and nothing else
    for (name, body) in [
        ("cw", "select x + 1 where x > 0"),
        ("cg", "select x + 1 group by x"),
        ("ch", "select x + 1 having true"),
        ("co", "select x + 1 order by 1"),
        ("cl", "select x + 1 limit 1"),
        ("cf", "select x + 1 offset 0"),
        ("cd", "select distinct x + 1"),
        ("cu", "select x + 1 union select 2"),
        ("cc", "with w as (select 1) select x + 1"),
        ("cfrom", "select x + n from (values (1)) v(n)"),
        ("csub", "select (select x + 1)"),
        ("cm", "select 1; select x + 1"),
    ] {
        ok(
            &mut s,
            &format!("create function {name}(x int) returns int language sql as '{body}'"),
        );
        refused(
            &mut s,
            &format!("create index on j ({name}(n))"),
            expression,
        );
    }
    for sql in [
        "create function fdt(d date) returns text language sql as 'select $1::text'",
        "create function fdn(d date) returns text language sql as 'select d::text'",
        "create function fok(x int) returns int language sql as 'select $1 * 2'",
        "alter table j add column v tsvector",
        "create index on j (fok(n))",
        "create index on j ((v @@ 'a'))",
        "create index on j ((extract(year from d)))",
    ] {
        ok(&mut s, sql);
    }
    for sql in [
        "create index on j (fdt(d))",
        "create index on j (fdn(d))",
        "create index on j ((s @@ 'a'))",
        "create index on j ((extract(year from t)))",
    ] {
        refused(&mut s, sql, expression);
    }
    // a function that calls itself is refused, not followed for ever
    ok(
        &mut s,
        "create function rr(x int) returns int language sql as 'select x'",
    );
    ok(
        &mut s,
        "create or replace function rr(x int) returns int language sql as 'select rr(x)'",
    );
    assert!(
        err_detail(&mut s, "create index on j (rr(n))")
            .0
            .starts_with("42")
    );
    let predicate = "functions in index predicate must be marked IMMUTABLE";
    for sql in [
        "create index on j (n) where pv(n) > 0",
        "create index on j (n) where random() > 0",
    ] {
        refused(&mut s, sql, predicate);
    }
    assert_eq!(
        ok(
            &mut s,
            "select count(*) from pg_indexes where tablename = 'j'"
        ),
        ["16"]
    );
    assert_eq!(ok(&mut s, "select n from j where fv(n) = 2"), ["1"]);
    child.kill().unwrap();
    child.wait().unwrap();
}
