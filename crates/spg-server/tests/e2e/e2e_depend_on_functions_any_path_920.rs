//! `pg_depend` lists the user functions a column default, a table's or a
//! domain's CHECK, an expression index and a view call, the same rows
//! whatever search path the reader has: pg_dump reads them with an empty
//! one, and without them it wrote a function after the table whose default
//! calls it, so the dump did not restore. A stored expression binds a call
//! when it is stored: another schema's function, a `public` one and a
//! built-in of a `public` function's name stay apart, and of two overloads
//! of one arity the one the argument types reach is the one recorded. A
//! stored generated column depends on what its expression calls, and a
//! quoted mixed-case name is kept as written. DROP FUNCTION refuses on the
//! same rows under an empty path. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

const SETUP: &[&str] = &[
    "create schema s2",
    "create schema s3",
    "create function public.f(int) returns int language sql immutable return $1",
    "create function s2.g() returns int language sql immutable return 2",
    "create function public.ov(int) returns int language sql immutable return 1",
    "create function public.ov(text) returns int language sql immutable return 2",
    "create function public.h(int) returns int language sql immutable return 1",
    "create function s3.h(int) returns int language sql immutable return 3",
    // shadowed by the built-in for a bare call
    "create function public.lower(text) returns text language sql immutable return 'u'",
    "create table public.t1 (a int default f(1), b int default s2.g(), c int default ov(1), \
     d int default ov('x'::text) check (f(d) > 0), e text default lower('X'), \
     g text default public.lower('Y'))",
    "create domain public.dm as int check (public.f(value) > 0)",
    "create table public.t2 (a int)",
    "create index t2i on public.t2 (f(a))",
    "create view public.v1 as select f(1) as x",
    "create view public.v2 as select s2.g() as y, lower('z') as z",
    "create function public.\"Fn\"(int) returns int language sql immutable return $1",
    "create table public.t5 (a int default \"Fn\"(1))",
    "create view public.v5 as select \"Fn\"(2) as x",
    "create schema \"Sx\"",
    "create function \"Sx\".\"Gx\"(int) returns int language sql immutable return 3",
    "create table public.t7 (a int default \"Sx\".\"Gx\"(1))",
    "create view public.v7 as select \"Sx\".\"Gx\"(1) as x",
    // lowercased, the name is the built-in's
    "create function public.\"Upper\"(text) returns text language sql immutable return $1",
    "create table public.t8 (a text default \"Upper\"('X'))",
    "create view public.v8 as select \"Upper\"('Y') as x",
    "set search_path = s3, public",
    "create table public.q2 (a int default h(1) check (h(a) > 0), \
     b int default public.h(2) check (public.h(b) > 0))",
    "create domain public.dq as int check (h(value) > 0)",
    "create index q2i on public.q2 (h(a))",
    "create index q2j on public.q2 (public.h(b))",
    "create view public.qv as select h(5) as x",
    // read under `s3, public`, adbin writes the call bare
    "create table public.q4 (a int, b int generated always as (s3.h(a)) stored)",
    "set search_path = ''",
    "create table public.t3 (a int default public.f(3) check (public.ov(a) > 0))",
    "create view public.v3 as select public.ov(1) as z",
];

const EDGES: &str = "select d.classid::int, coalesce(\
     (select 'default ' || c.relname || '.' || a.attname from pg_catalog.pg_attrdef ad \
      join pg_catalog.pg_class c on c.oid = ad.adrelid join pg_catalog.pg_attribute a \
      on a.attrelid = ad.adrelid and a.attnum = ad.adnum \
      where ad.oid::pg_catalog.int8 = d.objid::pg_catalog.int8), \
     (select 'constraint ' || conname from pg_catalog.pg_constraint c \
      where c.oid::pg_catalog.int8 = d.objid::pg_catalog.int8), \
     (select 'index ' || relname from pg_catalog.pg_class c \
      where c.oid::pg_catalog.int8 = d.objid::pg_catalog.int8), \
     (select 'rule ' || c.relname from pg_catalog.pg_rewrite r join pg_catalog.pg_class c \
      on c.oid = r.ev_class where r.oid::pg_catalog.int8 = d.objid::pg_catalog.int8)) as obj, \
     p.pronamespace::pg_catalog.regnamespace::text || '.' || p.proname || '(' \
     || pg_catalog.pg_get_function_identity_arguments(p.oid) || ')' as ref, d.deptype \
     from pg_catalog.pg_depend d join pg_catalog.pg_proc p on p.oid = d.refobjid \
     where d.refclassid = 'pg_catalog.pg_proc'::pg_catalog.regclass and p.pronamespace in \
     ('public'::pg_catalog.regnamespace, 's2'::pg_catalog.regnamespace, \
      's3'::pg_catalog.regnamespace, '\"Sx\"'::pg_catalog.regnamespace) order by 2, 3";

const WANT: &[&str] = &[
    "2606|constraint dm_check|public.f(integer)|n",
    "2606|constraint dq_check|s3.h(integer)|n",
    "2606|constraint q2_a_check|s3.h(integer)|n",
    "2606|constraint q2_b_check|public.h(integer)|n",
    "2606|constraint t1_d_check|public.f(integer)|n",
    "2606|constraint t3_a_check|public.ov(integer)|n",
    "2604|default q2.a|s3.h(integer)|n",
    "2604|default q2.b|public.h(integer)|n",
    "2604|default q4.b|s3.h(integer)|n",
    "2604|default t1.a|public.f(integer)|n",
    "2604|default t1.b|s2.g()|n",
    "2604|default t1.c|public.ov(integer)|n",
    "2604|default t1.d|public.ov(text)|n",
    "2604|default t1.g|public.lower(text)|n",
    "2604|default t3.a|public.f(integer)|n",
    "2604|default t5.a|public.Fn(integer)|n",
    "2604|default t7.a|\"Sx\".Gx(integer)|n",
    "2604|default t8.a|public.Upper(text)|n",
    "1259|index q2i|s3.h(integer)|n",
    "1259|index q2j|public.h(integer)|n",
    "1259|index t2i|public.f(integer)|n",
    "2618|rule qv|s3.h(integer)|n",
    "2618|rule v1|public.f(integer)|n",
    "2618|rule v2|s2.g()|n",
    "2618|rule v3|public.ov(integer)|n",
    "2618|rule v5|public.Fn(integer)|n",
    "2618|rule v7|\"Sx\".Gx(integer)|n",
    "2618|rule v8|public.Upper(text)|n",
];

#[test]
fn stored_calls_depend_on_their_functions_under_any_search_path() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in SETUP {
        ok(&mut s, sql);
    }
    assert_eq!(ok(&mut s, EDGES), WANT, "search_path = ''");
    ok(&mut s, "reset search_path");
    assert_eq!(ok(&mut s, EDGES), WANT, "the default search_path");
    ok(&mut s, "set search_path = s3, public");
    assert_eq!(ok(&mut s, EDGES), WANT, "search_path = s3, public");
}

#[test]
fn drop_function_refuses_on_stored_calls_under_an_empty_path() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in SETUP {
        ok(&mut s, sql);
    }
    let refused = |what: &str| {
        format!("2BP01 cannot drop function {what} because other objects depend on it")
    };
    assert_eq!(
        err_detail(&mut s, "drop function public.ov(text)"),
        (
            refused("public.ov(text)"),
            "default value for column d of table public.t1 depends on function public.ov(text)"
                .to_string()
        )
    );
    // postgresql also prints `constraint dq_check depends on function
    // s3.h(integer)` and `column b of table public.q4 depends on function
    // s3.h(integer)`, both missing here, and `index public.q2i` where this
    // prints `index q2i`
    let (msg, detail) = err_detail(&mut s, "drop function s3.h(int)");
    assert_eq!(msg, refused("s3.h(integer)"));
    for line in [
        "default value for column a of table public.q2 depends on function s3.h(integer)",
        "constraint q2_a_check on table public.q2 depends on function s3.h(integer)",
        "view public.qv depends on function s3.h(integer)",
    ] {
        assert!(detail.lines().any(|l| l == line), "{line}\n{detail}");
    }
    // PostgreSQL writes a mixed-case name quoted, `public."Fn"(integer)`,
    // `public."Upper"(text)`; only the text before the name is compared
    let mut refused_on = |sql: &str, default: &str, view: &str| {
        let (msg, detail) = err_detail(&mut s, sql);
        assert!(msg.starts_with("2BP01 cannot drop function "), "{msg}");
        let lines: Vec<&str> = detail.lines().collect();
        assert_eq!(lines.len(), 2, "{detail}");
        let want =
            format!("default value for column a of table public.{default} depends on function ");
        assert!(lines[0].starts_with(&want), "{detail}");
        assert!(
            lines[1].starts_with(&format!("view public.{view} depends on function ")),
            "{detail}"
        );
    };
    refused_on("drop function public.\"Fn\"(int)", "t5", "v5");
    refused_on("drop function \"Sx\".\"Gx\"(int)", "t7", "v7");
    refused_on("drop function public.\"Upper\"(text)", "t8", "v8");
    assert_eq!(
        err_detail(&mut s, "drop function public.lower(text)"),
        (
            refused("public.lower(text)"),
            "default value for column g of table public.t1 depends on function public.lower(text)"
                .to_string()
        )
    );
    // postgresql also prints `constraint dm_check depends on function
    // public.f(integer)`, missing here, and `index public.t2i` where this
    // prints `index t2i`
    let (msg, detail) = err_detail(&mut s, "drop function public.f(int)");
    assert_eq!(msg, refused("public.f(integer)"));
    for line in [
        "default value for column a of table public.t1 depends on function public.f(integer)",
        "constraint t1_d_check on table public.t1 depends on function public.f(integer)",
        "view public.v1 depends on function public.f(integer)",
        "default value for column a of table public.t3 depends on function public.f(integer)",
    ] {
        assert!(detail.lines().any(|l| l == line), "{line}\n{detail}");
    }
    ok(&mut s, "reset search_path");
    assert_eq!(
        err_detail(&mut s, "drop function s2.g()"),
        (
            refused("s2.g()"),
            "default value for column b of table t1 depends on function s2.g()\n\
             view v2 depends on function s2.g()"
                .to_string()
        )
    );
}
