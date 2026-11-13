//! A built-in call's argument is converted to the parameter type of the
//! overload the call reaches, and PostgreSQL 18.6 writes that conversion
//! into a view's, a CHECK's and an index predicate's text:
//! `to_char((d)::timestamp with time zone, 'YYYY'::text)`,
//! `round((n)::numeric, 1)`, `sqrt((s)::double precision)`. The overload is
//! chosen as PostgreSQL's function type resolution chooses it; a call that
//! returns numeric compares with `(0)::numeric`. SPG wrote the arguments
//! bare.

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const V_PLAIN: &str = " SELECT to_char((d)::timestamp with time zone, 'YYYY'::text) AS tc,\n    date_trunc('day'::text, (d)::timestamp with time zone) AS dt,\n    round((1)::numeric, 1) AS r1,\n    round((n)::numeric, 1) AS r2,\n    lpad(a, 4, '0'::text) AS lp,\n    length('abc'::text) AS le,\n    upper((v)::text) AS up,\n    abs((k)::integer) AS ak,\n    array_length(arr, 1) AS al,\n    COALESCE(n, 1) AS co,\n    power((n)::double precision, (2)::double precision) AS pw,\n    sqrt((n)::double precision) AS sq,\n    \"left\"((v)::text, 2) AS lf,\n    to_char(n, '999'::text) AS tn,\n    EXTRACT(year FROM d) AS ey,\n    date_part('year'::text, d) AS dp,\n    length((v)::text) AS lv,\n    octet_length((v)::text) AS ol,\n    abs(b) AS ab,\n    ln((b)::double precision) AS lnb,\n    (j -> 0) AS j0,\n    ((v)::text || 'x'::text) AS cv,\n    md5((v)::text) AS mv,\n    substr((v)::text, 2) AS sv\n   FROM t;";
const V_PRETTY: &str = " SELECT to_char(d::timestamp with time zone, 'YYYY'::text) AS tc,\n    date_trunc('day'::text, d::timestamp with time zone) AS dt,\n    round(1::numeric, 1) AS r1,\n    round(n::numeric, 1) AS r2,\n    lpad(a, 4, '0'::text) AS lp,\n    length('abc'::text) AS le,\n    upper(v::text) AS up,\n    abs(k::integer) AS ak,\n    array_length(arr, 1) AS al,\n    COALESCE(n, 1) AS co,\n    power(n::double precision, 2::double precision) AS pw,\n    sqrt(n::double precision) AS sq,\n    \"left\"(v::text, 2) AS lf,\n    to_char(n, '999'::text) AS tn,\n    EXTRACT(year FROM d) AS ey,\n    date_part('year'::text, d) AS dp,\n    length(v::text) AS lv,\n    octet_length(v::text) AS ol,\n    abs(b) AS ab,\n    ln(b::double precision) AS lnb,\n    j -> 0 AS j0,\n    v::text || 'x'::text AS cv,\n    md5(v::text) AS mv,\n    substr(v::text, 2) AS sv\n   FROM t;";
const CV_PLAIN: &str = " SELECT round((k)::numeric, 1) AS rk,\n    sqrt((k)::double precision) AS sk,\n    abs(s) AS a2,\n    exp((s)::double precision) AS es,\n    date_trunc('month'::text, ((d + 1))::timestamp with time zone) AS dm,\n    length(upper((v)::text)) AS lu,\n    to_char(now(), 'YYYY'::text) AS tn,\n    concat(v, n) AS cc,\n    NULLIF(n, 0) AS nf,\n    octet_length(NULL::text) AS on1\n   FROM c;";
const CV_PRETTY: &str = " SELECT round(k::numeric, 1) AS rk,\n    sqrt(k::double precision) AS sk,\n    abs(s) AS a2,\n    exp(s::double precision) AS es,\n    date_trunc('month'::text, (d + 1)::timestamp with time zone) AS dm,\n    length(upper(v::text)) AS lu,\n    to_char(now(), 'YYYY'::text) AS tn,\n    concat(v, n) AS cc,\n    NULLIF(n, 0) AS nf,\n    octet_length(NULL::text) AS on1\n   FROM c;";
const PV_PLAIN: &str = " SELECT sqrt(2.5) AS s25,\n    x.sqrt(s) AS xs,\n    sqrt((s)::double precision) AS ps,\n    array_position(arr, n, (s)::integer) AS ap,\n    array_length(arr, (s)::integer) AS al,\n    \"substring\"('abc'::text, (s)::integer) AS su,\n    pg_typeof(s) AS ty\n   FROM p;";
const PV_PRETTY: &str = " SELECT sqrt(2.5) AS s25,\n    x.sqrt(s) AS xs,\n    sqrt(s::double precision) AS ps,\n    array_position(arr, n, s::integer) AS ap,\n    array_length(arr, s::integer) AS al,\n    \"substring\"('abc'::text, s::integer) AS su,\n    pg_typeof(s) AS ty\n   FROM p;";
const QV: &str = " SELECT abs('3000000000'::bigint) AS a,\n    abs('-3000000000'::bigint) AS m,\n    round(('3000000000'::bigint)::double precision) AS r,\n    power((b)::double precision, ('3000000000'::bigint)::double precision) AS p,\n    power((b)::double precision, NULL::double precision) AS pn\n   FROM q;";
const CHECKS: &str = "CHECK ((to_char((d)::timestamp with time zone, 'YYYY'::text) <> 'x'::text)) | CHECK ((round((n)::numeric, 1) > (0)::numeric)) | CHECK ((length((v)::text) < 9))";
const INDEX: &str = "CREATE INDEX ci ON public.c USING btree (n) WHERE (sqrt((s)::double precision) > (1)::double precision)";

#[test]
fn an_argument_is_written_with_its_conversion_to_the_overload() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "create domain di as integer",
        "create table t (d date, n int, v varchar(5), a text, arr int[], k di, ts timestamp, r real, b bigint, j jsonb)",
        "create view v as select to_char(d, 'YYYY') as tc, date_trunc('day', d) as dt, round(1, 1) as r1, round(n, 1) as r2, lpad(a, 4, '0') as lp, length('abc') as le, upper(v) as up, abs(k) as ak, array_length(arr, 1) as al, coalesce(n, 1) as co, power(n, 2) as pw, sqrt(n) as sq, left(v, 2) as lf, to_char(n, '999') as tn, extract(year from d) as ey, date_part('year', d) as dp, length(v) as lv, octet_length(v) as ol, abs(b) as ab, ln(b) as lnb, j -> 0 as j0, v || 'x' as cv, md5(v) as mv, substr(v, 2) as sv from t",
        "create table c (d date, n int, v varchar(5), k di, s smallint, check (to_char(d, 'YYYY') <> 'x'), check (round(n, 1) > 0), check (length(v) < 9))",
        "create index ci on c (n) where sqrt(s) > 1",
        "create schema x",
        "create function x.sqrt(smallint) returns smallint language sql immutable as 'select $1'",
        "create table p (arr int[], n int, s smallint)",
        "create table q (b bigint)",
        "create view qv as select abs(3000000000) as a, abs(-3000000000) as m, \
         round(3000000000) as r, power(b, 3000000000) as p, power(b, null) as pn from q",
        "create view pv as select sqrt(2.5) as s25, x.sqrt(s) as xs, pg_catalog.sqrt(s) as ps, \
         array_position(arr, n, s) as ap, array_length(arr, s) as al, substring('abc', s) as su, \
         pg_typeof(s) as ty from p",
        "create view cv as select round(k, 1) as rk, sqrt(k) as sk, abs(s) as a2, exp(s) as es, date_trunc('month', d + 1) as dm, length(upper(v)) as lu, to_char(now(), 'YYYY') as tn, concat(v, n) as cc, nullif(n, 0) as nf, octet_length(null) as on1 from c",
    ] {
        ok(&mut s, sql);
    }
    let child = across_restarts(&dir, child, |s| {
        for (sql, want) in [
            ("select pg_get_viewdef('v')", V_PLAIN),
            ("select pg_get_viewdef('v', true)", V_PRETTY),
            ("select pg_get_viewdef('cv')", CV_PLAIN),
            ("select pg_get_viewdef('cv', true)", CV_PRETTY),
            ("select pg_get_viewdef('pv')", PV_PLAIN),
            ("select pg_get_viewdef('pv', true)", PV_PRETTY),
            ("select pg_get_viewdef('qv')", QV),
            (
                "select string_agg(pg_get_constraintdef(oid), ' | ' order by conname) \
                 from pg_constraint where conrelid = 'c'::regclass",
                CHECKS,
            ),
            ("select pg_get_indexdef('ci'::regclass)", INDEX),
        ] {
            assert_eq!(one(s, sql), want, "{sql}");
        }
    });
    let _guard = crate::common::ChildGuard(child);
}

const OV_PLAIN: &str = " SELECT (d + 1) AS o1,\n    (d - 1) AS o2,\n    (d - d) AS o3,\n    (ts + iv) AS o4,\n    (iv * (2)::double precision) AS o5,\n    (j @> '{\"a\": 1}'::jsonb) AS o8,\n    (j ? 'a'::text) AS o9,\n    (js -> 'a'::text) AS o11,\n    (js ->> 0) AS o12,\n    (arr @> ARRAY[1]) AS o13,\n    (a ~ 'x'::text) AS o15,\n    ((v)::text ~ 'x'::text) AS o16,\n    (a ~~ 'x%'::text) AS o17,\n    ((v)::text ~~* 'x'::text) AS o18,\n    (s + n) AS o19,\n    (s + 1) AS o20,\n    (n % 3) AS o21,\n    ((n)::double precision ^ (2)::double precision) AS o22,\n    (b * s) AS o23,\n    (r * f) AS o24,\n    (nm / (n)::numeric) AS o25,\n    (bt & '1010'::\"bit\") AS o26,\n    (bt << 1) AS o27,\n    (ip << '10.0.0.0/8'::inet) AS o28,\n    (d + (ts)::time without time zone) AS o29,\n    (iv / (2.5)::double precision) AS o30,\n    ((ts)::timestamp with time zone - tz) AS o31,\n    (j - 'a'::text) AS o32,\n    (j || '{}'::jsonb) AS o33,\n    (- n) AS o34,\n    (n & (s)::integer) AS o35,\n    (a !~ 'y'::text) AS o36,\n    (a !~~ 'z'::text) AS o37,\n    (d - '2020-01-01'::date) AS o38,\n    (j -> (v)::text) AS o41\n   FROM o;";
const OV_PRETTY: &str = " SELECT d + 1 AS o1,\n    d - 1 AS o2,\n    d - d AS o3,\n    ts + iv AS o4,\n    iv * 2::double precision AS o5,\n    j @> '{\"a\": 1}'::jsonb AS o8,\n    j ? 'a'::text AS o9,\n    js -> 'a'::text AS o11,\n    js ->> 0 AS o12,\n    arr @> ARRAY[1] AS o13,\n    a ~ 'x'::text AS o15,\n    v::text ~ 'x'::text AS o16,\n    a ~~ 'x%'::text AS o17,\n    v::text ~~* 'x'::text AS o18,\n    s + n AS o19,\n    s + 1 AS o20,\n    n % 3 AS o21,\n    n::double precision ^ 2::double precision AS o22,\n    b * s AS o23,\n    r * f AS o24,\n    nm / n::numeric AS o25,\n    bt & '1010'::\"bit\" AS o26,\n    bt << 1 AS o27,\n    ip << '10.0.0.0/8'::inet AS o28,\n    d + ts::time without time zone AS o29,\n    iv / 2.5::double precision AS o30,\n    ts::timestamp with time zone - tz AS o31,\n    j - 'a'::text AS o32,\n    j || '{}'::jsonb AS o33,\n    - n AS o34,\n    n & s::integer AS o35,\n    a !~ 'y'::text AS o36,\n    a !~~ 'z'::text AS o37,\n    d - '2020-01-01'::date AS o38,\n    j -> v::text AS o41\n   FROM o;";
const RX_PLAIN: &str = " SELECT ((v)::text ~ 'x'::text) AS a,\n    ((v)::text !~* 'y'::text) AS b,\n    ((v)::text ^@ 'z'::text) AS c,\n    (c ~ 'q'::text) AS d,\n    ((v)::text ~ similar_to_escape('w%'::text)) AS e,\n    (a ~ (v)::text) AS f\n   FROM r;";
const RX_PRETTY: &str = " SELECT v::text ~ 'x'::text AS a,\n    v::text !~* 'y'::text AS b,\n    v::text ^@ 'z'::text AS c,\n    c ~ 'q'::text AS d,\n    v::text ~ similar_to_escape('w%'::text) AS e,\n    a ~ v::text AS f\n   FROM r;";

/// An operator's operand is converted to the operand type of the operator
/// it reaches, an untyped string typed as it: `(j ->> 'k'::text)`,
/// `(now() - (ts)::timestamp with time zone)`, `((v)::text ~ 'x'::text)`.
#[test]
fn an_operand_is_written_with_its_conversion_to_the_operator() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "create table o (d date, ts timestamp, tz timestamptz, iv interval, j jsonb, js json, arr int[], a text, v varchar(5), s smallint, n int, b bigint, r real, f float8, nm numeric, bt bit(4), ip inet)",
        "create view ov as select d + 1 as o1, d - 1 as o2, d - d as o3, ts + iv as o4, iv * 2 as o5, j @> '{\"a\":1}' as o8, j ? 'a' as o9, js -> 'a' as o11, js ->> 0 as o12, arr @> array[1] as o13, a ~ 'x' as o15, v ~ 'x' as o16, a like 'x%' as o17, v ilike 'x' as o18, s + n as o19, s + 1 as o20, n % 3 as o21, n ^ 2 as o22, b * s as o23, r * f as o24, nm / n as o25, bt & B'1010' as o26, bt << 1 as o27, ip << '10.0.0.0/8' as o28, d + ts::time as o29, iv / 2.5 as o30, ts - tz as o31, j - 'a' as o32, j || '{}' as o33, -n as o34, n & s as o35, a !~ 'y' as o36, a not like 'z' as o37, d - '2020-01-01' as o38, j -> v as o41 from o",
        "create table r (v varchar(5), c char(3), a text)",
        "create view x as select v ~ 'x' as a, v !~* 'y' as b, v ^@ 'z' as c, c ~ 'q' as d, v similar to 'w%' as e, a ~ v as f from r",
    ] {
        ok(&mut s, sql);
    }
    let child = across_restarts(&dir, child, |s| {
        for (sql, want) in [
            ("select pg_get_viewdef('ov')", OV_PLAIN),
            ("select pg_get_viewdef('ov', true)", OV_PRETTY),
            ("select pg_get_viewdef('x')", RX_PLAIN),
            ("select pg_get_viewdef('x', true)", RX_PRETTY),
        ] {
            assert_eq!(one(s, sql), want, "{sql}");
        }
    });
    let _guard = crate::common::ChildGuard(child);
}

const K0: &str = " SELECT (now() > ts) AS c1,\n    (d < tz) AS c2,\n    ((v)::text = 'x'::text) AS c3,\n    (c = 'ab'::bpchar) AS c4,\n    (a = (v)::text) AS c5,\n    (m = 'a'::mood) AS c6,\n    ((k)::integer = 1) AS c7,\n    (n + 1) AS c8,\n    (s = n) AS c9,\n    (j = '{}'::jsonb) AS c10,\n    (nm > (1)::numeric) AS c11,\n    (b = '\\x00'::bytea) AS c12,\n    (d = '2020-01-01'::date) AS c13,\n    (a <> 'q'::text) AS c14,\n    ((v)::text || 'x'::text) AS c15,\n    (a || (v)::text) AS c16,\n    (arr = '{1}'::integer[]) AS c17,\n    (ts >= d) AS c18,\n    (a IS DISTINCT FROM (v)::text) AS c19,\n    (NOT (n IS DISTINCT FROM s)) AS c20,\n    (a || n) AS c21,\n    (n || a) AS c22\n   FROM k;";
const K1: &str = " SELECT now() > ts AS c1,\n    d < tz AS c2,\n    v::text = 'x'::text AS c3,\n    c = 'ab'::bpchar AS c4,\n    a = v::text AS c5,\n    m = 'a'::mood AS c6,\n    k::integer = 1 AS c7,\n    n + 1 AS c8,\n    s = n AS c9,\n    j = '{}'::jsonb AS c10,\n    nm > 1::numeric AS c11,\n    b = '\\x00'::bytea AS c12,\n    d = '2020-01-01'::date AS c13,\n    a <> 'q'::text AS c14,\n    v::text || 'x'::text AS c15,\n    a || v::text AS c16,\n    arr = '{1}'::integer[] AS c17,\n    ts >= d AS c18,\n    a IS DISTINCT FROM v::text AS c19,\n    NOT n IS DISTINCT FROM s AS c20,\n    a || n AS c21,\n    n || a AS c22\n   FROM k;";
const K2: &str = " SELECT (n = 1) AS a1,\n    (b = '1'::bigint) AS a2,\n    (nm > 1.5) AS a3,\n    (f > '1.5'::double precision) AS a4,\n    (r > '2'::real) AS a5,\n    (t = true) AS a6,\n    (s = '3'::smallint) AS a7,\n    (d = '2020-01-01'::date) AS a8,\n    (iv > '1 day'::interval) AS a9,\n    round(nm, 1) AS a10,\n    (n = '-1'::integer) AS a11,\n    (c = 'x'::bpchar) AS a12,\n    ((v)::text = 'y'::text) AS a13,\n    abs('-2'::double precision) AS a14\n   FROM z;";
const K3: &str = " SELECT a + b * c AS p1,\n    (a + b) * c AS p2,\n    a - (b - c) AS p3,\n    a - b - c AS p4,\n    a * (b + c) AS p5,\n    a / (b * c) AS p6,\n    a % b + c AS p7,\n    d * a::numeric + 1::numeric AS p8,\n    (j ->> 'x'::text) || t AS p9,\n    t || (j ->> 'y'::text) AS p10,\n    (a & b) | c AS p11,\n    a << (b + c) AS p12,\n    (a << b) + c AS p13,\n    ts + iv * 2::double precision AS p14,\n    (- a) + b AS p15,\n    a + (- b) AS p16,\n    (a + b) > c AS p17,\n    (a + b) > (c * 2) AS p18,\n    (j -> 'a'::text) ->> 'b'::text AS p19\n   FROM w;";
const K4: &str =
    "CHECK ((a + b * c) > 10) | CHECK (((a + b) * c) > 0) | CHECK ((a - (b - c)) <> d)";
const K5: &str = " SELECT (a || b) || a AS q1,\n    a || (b || a) AS q2,\n    (n + m) || a AS q3,\n    a || (n + m) AS q4,\n    a || (j ->> 'k'::text) AS q5,\n    (a || b) = a AS q6,\n    a || (- n) AS q7\n   FROM cc;";

/// A comparison types its untyped side as the operator it reaches
/// (`c = 'ab'::bpchar`, `arr = '{1}'::integer[]`), an integer or numeric
/// constant is folded bare unless negative (`n + 1`, `n = '-1'::integer`),
/// and the pretty form parenthesises an operator under any operator but
/// arithmetic under looser arithmetic.
#[test]
fn an_operand_and_its_constant_are_written_as_postgresql_writes_them() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "create domain di as integer",
        "create type mood as enum ('a', 'b')",
        "create table k (n int, s smallint, ts timestamp, tz timestamptz, d date, v varchar(4), c char(2), a text, m mood, k di, j jsonb, nm numeric, b bytea, arr int[])",
        "create view kv as select now() > ts as c1, d < tz as c2, v = 'x' as c3, c = 'ab' as c4, a = v as c5, m = 'a' as c6, k = 1 as c7, n + '1' as c8, s = n as c9, j = '{}' as c10, nm > 1 as c11, b = '\\x00' as c12, d = '2020-01-01' as c13, a <> 'q' as c14, v || 'x' as c15, a || v as c16, arr = '{1}' as c17, ts >= d as c18, a is distinct from v as c19, n is not distinct from s as c20, a || n as c21, n || a as c22 from k",
        "create table z (n int, b bigint, nm numeric, f float8, r real, t bool, s smallint, d date, iv interval, c char(3), v varchar(3))",
        "create view zv as select n = '1' as a1, b = '1' as a2, nm > '1.5' as a3, f > '1.5' as a4, r > '2' as a5, t = 't' as a6, s = '3' as a7, d = '2020-01-01' as a8, iv > '1 day' as a9, round(nm, '1') as a10, n = '-1' as a11, c = 'x' as a12, v = 'y' as a13, abs('-2') as a14 from z",
        "create table w (a int, b int, c int, d numeric, j jsonb, t text, ts timestamp, iv interval)",
        "create view wv as select a + b * c as p1, (a + b) * c as p2, a - (b - c) as p3, (a - b) - c as p4, a * (b + c) as p5, a / (b * c) as p6, a % b + c as p7, d * a + 1 as p8, (j ->> 'x') || t as p9, t || (j ->> 'y') as p10, a & b | c as p11, a << b + c as p12, (a << b) + c as p13, ts + iv * 2 as p14, -a + b as p15, a + -b as p16, (a + b) > c as p17, a + b > c * 2 as p18, j -> 'a' ->> 'b' as p19 from w",
        "create table w2 (a int, b int, c int, d int, check (a + b * c > 10), check ((a + b) * c > 0), check (a - (b - c) <> d))",
        "create table cc (a text, b text, n int, m int, j jsonb)",
        "create view ccv as select a || b || a as q1, a || (b || a) as q2, (n + m) || a as q3, a || n + m as q4, a || (j ->> 'k') as q5, (a || b) = a as q6, a || -n as q7 from cc",
    ] {
        ok(&mut s, sql);
    }
    let child = across_restarts(&dir, child, |s| {
        for (sql, want) in [
            ("select pg_get_viewdef('kv')", K0),
            ("select pg_get_viewdef('kv', true)", K1),
            ("select pg_get_viewdef('zv')", K2),
            ("select pg_get_viewdef('wv', true)", K3),
            (
                "select string_agg(pg_get_constraintdef(oid, true), ' | ' order by conname) from pg_constraint where conrelid = 'w2'::regclass",
                K4,
            ),
            ("select pg_get_viewdef('ccv', true)", K5),
        ] {
            assert_eq!(one(s, sql), want, "{sql}");
        }
    });
    let _guard = crate::common::ChildGuard(child);
}
