//! A stored expression binds a call when it is made. Under
//! `search_path = public, pg_catalog` a user function `public.lower(text)`
//! wins over the built-in, and a column default, a CHECK, a stored
//! generated column, an index key and predicate, a domain's default and
//! CHECK and a SQL-standard routine body keep calling it under any later
//! path, the empty one pg_dump uses too; they are written back with the
//! schema where the path would reach the built-in. A call the built-in
//! answered when it was made stays the built-in's under the default path.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{across_restarts, err, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const SETUP: &[&str] = &[
    // strict keeps PostgreSQL from inlining it, so its plan uses the index
    "create function public.lower(text) returns text language sql immutable strict return 'u'",
    "create table public.b0 (a text default lower('Z'))",
    "set search_path = public, pg_catalog",
    "create table t_def (id int, a text default lower('Z'))",
    "create table t_chk (a text check (lower(a) = 'u'))",
    "create table t_gen (a text, g text generated always as (lower(a)) stored)",
    "create table t_idx (a text)",
    "create unique index t_idx_l on t_idx (lower(a))",
    "create table t_prd (a text, k int)",
    "create unique index t_prd_k on t_prd (k) where lower(a) = 'u'",
    "create table t_add (a text)",
    "alter table t_add add column g text generated always as (lower(a)) stored",
    "alter table t_add add column c text",
    "alter table t_add alter column c set default lower('Y')",
    "create domain dm as text default lower('Z') check (lower(value) = 'u')",
    "create table t_dom (id int, x dm)",
    "create function fa() returns text language sql begin atomic select lower('Z'); end",
    "create function fq(x text) returns text language sql return lower(x)",
    "set search_path = ''",
];

/// The column defaults of the tables `rels` names, deparsed.
fn defaults(rels: &str) -> String {
    format!(
        "select c.relname || '.' || a.attname, \
         pg_catalog.pg_get_expr(d.adbin, d.adrelid) from pg_catalog.pg_attrdef d \
         join pg_catalog.pg_class c on c.oid = d.adrelid join pg_catalog.pg_attribute a \
         on a.attrelid = d.adrelid and a.attnum = d.adnum \
         where c.relname in ({rels}) order by 1"
    )
}

fn values(s: &mut std::net::TcpStream) {
    assert_eq!(
        ok(s, "select id, a from public.t_def order by id"),
        ["1|u", "2|u"]
    );
    assert_eq!(ok(s, "select a, g from public.t_gen"), ["X|u"]);
    assert_eq!(ok(s, "select a, g, c from public.t_add"), ["X|u|u"]);
    assert_eq!(
        ok(s, "select id, x from public.t_dom order by id"),
        ["1|u", "2|W"]
    );
    assert_eq!(ok(s, "select public.fa(), public.fq('Q')"), ["u|u"]);
    assert_eq!(ok(s, "select a from public.b0"), ["z"]);
}

#[test]
fn a_stored_call_keeps_the_user_function_it_was_made_with() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in SETUP {
        ok(&mut s, sql);
    }
    ok(&mut s, "insert into public.t_def (id) values (1)");
    ok(&mut s, "insert into public.t_chk values ('X')");
    ok(&mut s, "insert into public.t_gen (a) values ('X')");
    ok(&mut s, "insert into public.t_idx values ('A')");
    assert!(
        err(&mut s, "insert into public.t_idx values ('B')")
            .starts_with("23505 duplicate key value violates unique constraint \"t_idx_l\"")
    );
    ok(&mut s, "insert into public.t_prd values ('A', 1)");
    assert!(err(&mut s, "insert into public.t_prd values ('B', 1)").starts_with("23505 "));
    ok(&mut s, "insert into public.t_add (a) values ('X')");
    ok(&mut s, "insert into public.t_dom (id) values (1)");
    ok(&mut s, "insert into public.t_dom values (2, 'W')");
    ok(&mut s, "insert into public.b0 default values");
    ok(&mut s, "reset search_path");
    ok(&mut s, "insert into t_def (id) values (2)");
    ok(&mut s, "insert into t_chk values ('Y')");
    let child = across_restarts(&dir, child, |s| {
        ok(s, "set search_path = ''");
        values(s);
    });
    let _guard = crate::common::ChildGuard(child);
    let mut s = crate::e2e_drop_column_920::reconnect(&dir);
    ok(&mut s, "set search_path = ''");
    assert_eq!(
        ok(&mut s, &defaults("'b0', 't_def', 't_gen', 't_add'")),
        [
            "b0.a|lower('Z'::text)",
            "t_add.c|public.lower('Y'::text)",
            "t_add.g|public.lower(a)",
            "t_def.a|public.lower('Z'::text)",
            "t_gen.g|public.lower(a)",
        ]
    );
    assert_eq!(
        ok(
            &mut s,
            "select pg_catalog.pg_get_constraintdef(oid) from pg_catalog.pg_constraint \
             where conname = 't_chk_a_check'"
        ),
        ["CHECK ((public.lower(a) = 'u'::text))"]
    );
    assert_eq!(
        ok(
            &mut s,
            "select pg_catalog.pg_get_indexdef('public.t_idx_l'::pg_catalog.regclass), \
             pg_catalog.pg_get_indexdef('public.t_prd_k'::pg_catalog.regclass)"
        ),
        [
            "CREATE UNIQUE INDEX t_idx_l ON public.t_idx USING btree (public.lower(a))|\
          CREATE UNIQUE INDEX t_prd_k ON public.t_prd USING btree (k) \
          WHERE (public.lower(a) = 'u'::text)"
        ]
    );
    assert_eq!(
        ok(
            &mut s,
            "select pg_catalog.pg_get_functiondef('public.fa'::pg_catalog.regproc)"
        ),
        [
            "CREATE OR REPLACE FUNCTION public.fa()\n RETURNS text\n LANGUAGE sql\nBEGIN ATOMIC\n \
          SELECT public.lower('Z'::text) AS lower;\nEND\n"
        ]
    );
    // where the path reaches the user function first, the call is bare
    ok(&mut s, "set search_path = public, pg_catalog");
    assert_eq!(
        ok(&mut s, &defaults("'t_def', 't_gen', 't_add'")),
        [
            "t_add.c|lower('Y'::text)",
            "t_add.g|lower(a)",
            "t_def.a|lower('Z'::text)",
            "t_gen.g|lower(a)",
        ]
    );
    // the bare name reaches the user function the index key calls
    let query = "select a from t_idx where lower(a) = 'u'";
    assert_eq!(
        ok(&mut s, &format!("explain (costs off) {query}")),
        [
            "Index Scan using t_idx_l on t_idx",
            "  Index Cond: (lower(a) = 'u'::text)",
        ]
    );
    assert_eq!(ok(&mut s, query), ["A"]);
    // under the default path it is the built-in, which the index does not hold
    ok(&mut s, "reset search_path");
    assert_eq!(
        ok(&mut s, &format!("explain (costs off) {query}")),
        ["Seq Scan on t_idx", "  Filter: (lower(a) = 'u'::text)"]
    );
    assert_eq!(ok(&mut s, query), Vec::<String>::new());
}
