//! 9.2.0 — a view or materialized view binds the user collations its body
//! names when it is made, as PostgreSQL 18.6 does: REFRESH and every read
//! use that collation under any search path, and pg_get_viewdef writes it
//! bare where the path finds it and with its schema elsewhere. Expected
//! values are PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

const SETUP: &[(&str, &str)] = &[
    ("create schema s", ""),
    ("create collation s.c (provider = icu, locale = 'und')", ""),
    (
        "create collation public.pc (provider = icu, locale = 'und')",
        "",
    ),
    ("create table public.t (x text)", ""),
    ("insert into public.t values ('B'), ('a'), ('C'), ('b')", ""),
    ("set search_path = s, public", ""),
    (
        "create materialized view public.mv as select x from public.t order by x collate c",
        "",
    ),
    (
        "create view public.v as select x collate c as a, x collate pc as b from public.t order by x collate c",
        "",
    ),
];

#[test]
fn a_refresh_sorts_by_the_collation_bound_at_create() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(&mut s, SETUP);
    check(
        &mut s,
        &[
            ("select string_agg(x, ',') from public.mv", "a,b,B,C"),
            ("set search_path = public", ""),
            ("refresh materialized view public.mv", ""),
            ("select string_agg(x, ',') from public.mv", "a,b,B,C"),
            ("set search_path = ''", ""),
            ("refresh materialized view public.mv", ""),
            ("select string_agg(x, ',') from public.mv", "a,b,B,C"),
        ],
    );
}

#[test]
fn a_view_reads_the_collation_bound_at_create() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(&mut s, SETUP);
    check(
        &mut s,
        &[
            ("set search_path = public", ""),
            ("select string_agg(a, ',') from public.v", "a,b,B,C"),
            ("set search_path = ''", ""),
            ("select string_agg(a, ',') from public.v", "a,b,B,C"),
        ],
    );
}

#[test]
fn a_bound_collation_is_written_for_the_path() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(&mut s, SETUP);
    let mv = |c: &str, t: &str| format!(" SELECT x\n   FROM {t}\n  ORDER BY (x COLLATE {c});");
    let v = |c: &str, p: &str, t: &str| {
        format!(
            " SELECT (x COLLATE {c}) AS a,\n    (x COLLATE {p}) AS b\n   FROM {t}\n  ORDER BY (x COLLATE {c});"
        )
    };
    let cases = [
        ("s, public", mv("c", "t"), v("c", "pc", "t")),
        ("public", mv("s.c", "t"), v("s.c", "pc", "t")),
        (
            "''",
            mv("s.c", "public.t"),
            v("s.c", "public.pc", "public.t"),
        ),
    ];
    for (path, mv, v) in cases {
        check(
            &mut s,
            &[
                (&format!("set search_path = {path}"), ""),
                ("select pg_get_viewdef('public.mv'::regclass)", &mv),
                (
                    "select definition from pg_matviews where matviewname = 'mv'",
                    &mv,
                ),
                ("select pg_get_viewdef('public.v'::regclass)", &v),
                ("select definition from pg_views where viewname = 'v'", &v),
            ],
        );
    }
}

/// A body given as a string is not bound: PostgreSQL 18.6 resolves its
/// collation names when it runs, under the caller's path.
#[test]
fn a_string_body_resolves_its_collation_under_the_callers_path() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(&mut s, SETUP);
    let missing = "ERROR:  42704: collation \"c\" for encoding \"UTF8\" does not exist";
    check(
        &mut s,
        &[
            (
                "create function public.fq(text, text) returns boolean language sql as 'select $1 < $2 collate c'",
                "",
            ),
            (
                "create function public.fp(text, text) returns boolean language plpgsql as $$ begin return $1 < $2 collate c; end $$",
                "",
            ),
            ("select public.fq('a', 'B'), public.fp('a', 'B')", "t|t"),
            ("set search_path = public", ""),
            ("select public.fq('a', 'B')", missing),
            ("select public.fp('a', 'B')", missing),
        ],
    );
}

/// A SQL-standard body, `RETURN …` or `BEGIN ATOMIC … END`, is bound when
/// the routine is made, as a view is: PostgreSQL 18.6 calls it under any
/// path with the collation the path found then.
#[test]
fn a_standard_body_uses_the_collation_bound_at_create() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(&mut s, SETUP);
    let calls = [
        ("select public.fr('a', 'B'), public.fa('a', 'B')", "t|t"),
        ("select string_agg(x, ',') from public.fs() x", "a,b,B,C"),
        ("call public.pa(null)", "t"),
    ];
    check(
        &mut s,
        &[
            (
                "create function public.fr(text, text) returns boolean language sql return $1 < $2 collate c",
                "",
            ),
            (
                "create function public.fa(text, text) returns boolean language sql begin atomic select $1 < $2 collate c; end",
                "",
            ),
            (
                "create function public.fs() returns setof text language sql begin atomic select x from (values ('B'), ('a'), ('C'), ('b')) v(x) order by x collate c; end",
                "",
            ),
            (
                "create procedure public.pa(inout r boolean) language sql begin atomic select 'a' < 'B' collate c; end",
                "",
            ),
        ],
    );
    check(&mut s, &calls);
    check(&mut s, &[("set search_path = public", "")]);
    check(&mut s, &calls);
    check(&mut s, &[("set search_path = ''", "")]);
    check(&mut s, &calls);
}

/// A bound collation is followed when its schema is renamed, or it is
/// renamed or moved, as PostgreSQL 18.6 follows its oid.
#[test]
fn a_bound_collation_follows_a_rename() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(&mut s, SETUP);
    check(
        &mut s,
        &[
            ("create schema t2", ""),
            (
                "create function public.fr(text, text) returns boolean language sql return $1 < $2 collate c",
                "",
            ),
            ("set search_path = public", ""),
        ],
    );
    let reads = |at: &str| {
        let def = format!(" SELECT x\n   FROM t\n  ORDER BY (x COLLATE {at});");
        [
            ("select string_agg(a, ',') from public.v", "a,b,B,C".into()),
            ("refresh materialized view public.mv", String::new()),
            ("select string_agg(x, ',') from public.mv", "a,b,B,C".into()),
            ("select public.fr('a', 'B')", "t".into()),
            (
                "select definition from pg_matviews where matviewname = 'mv'",
                def,
            ),
        ]
    };
    for (alter, at) in [
        ("alter schema s rename to s2", "s2.c"),
        ("alter collation s2.c rename to d", "s2.d"),
        ("alter collation s2.d set schema t2", "t2.d"),
    ] {
        check(&mut s, &[(alter, "")]);
        let cases = reads(at);
        let cases: Vec<(&str, &str)> = cases.iter().map(|(q, w)| (*q, w.as_str())).collect();
        check(&mut s, &cases);
    }
}
