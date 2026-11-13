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
