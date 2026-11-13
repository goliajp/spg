//! A domain column handed to an operator or a function is coerced to its
//! base type, and PostgreSQL 18.6 writes that coercion into a view's, a
//! CHECK's and an index predicate's text: `dbl((a)::integer)`,
//! `((a)::integer + 1)`. SPG wrote the column bare. A column standing
//! alone, or cast to its own domain, stays bare; a cast past the base type
//! starts from the column (`(a)::numeric`).

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_domain_column_is_written_with_its_coercion() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "create domain di as integer",
        "create domain dt as text",
        "create table t (a di, s dt, n numeric, r real, check (a > 0), check (s <> ''))",
        "create function dbl(integer) returns integer language sql immutable as 'select $1 * 2'",
        "create view v as select dbl(a), a + 1 as p, s || 'x' as c, a, a::di as same, \
         a::integer as ai, a::bigint as b, a > n as gt, a * r as fr, (a + 1) * 2 as nest \
         from t where a > 0 order by a",
        "create table u (k di)",
        "create view vj as select t.a + u.k as sum, upper(t.s) from t join u on t.a = u.k",
        "create index ti on t (a) where a > 5",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "select pg_get_viewdef('v')",
            " SELECT dbl((a)::integer) AS dbl,\n    ((a)::integer + 1) AS p,\n    \
             ((s)::text || 'x'::text) AS c,\n    a,\n    a AS same,\n    (a)::integer AS ai,\n    (a)::bigint AS b,\n    \
             ((a)::numeric > n) AS gt,\n    ((a)::double precision * r) AS fr,\n    \
             (((a)::integer + 1) * 2) AS nest\n   FROM t\n  WHERE ((a)::integer > 0)\n  ORDER BY a;",
        ),
        (
            "select pg_get_viewdef('v', true)",
            " SELECT dbl(a::integer) AS dbl,\n    a::integer + 1 AS p,\n    \
             s::text || 'x'::text AS c,\n    a,\n    a AS same,\n    a::integer AS ai,\n    a::bigint AS b,\n    \
             a::numeric > n AS gt,\n    a::double precision * r AS fr,\n    \
             (a::integer + 1) * 2 AS nest\n   FROM t\n  WHERE a::integer > 0\n  ORDER BY a;",
        ),
        (
            "select pg_get_viewdef('vj')",
            " SELECT ((t.a)::integer + (u.k)::integer) AS sum,\n    upper((t.s)::text) AS upper\n   \
             FROM (t\n     JOIN u ON (((t.a)::integer = (u.k)::integer)));",
        ),
        (
            "select string_agg(pg_get_constraintdef(oid), ' | ' order by conname) \
             from pg_constraint where conrelid = 't'::regclass",
            "CHECK (((a)::integer > 0)) | CHECK (((s)::text <> ''::text))",
        ),
        (
            "select pg_get_indexdef('ti'::regclass)",
            "CREATE INDEX ti ON public.t USING btree (a) WHERE ((a)::integer > 5)",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
