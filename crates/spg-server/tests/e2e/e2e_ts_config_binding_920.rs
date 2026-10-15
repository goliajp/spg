//! 9.2.0 — a text search configuration a view, materialized view or index
//! names by a constant is bound when the object is made.
//!
//! SPG kept the name as written and looked it up on every use, under the
//! search path of the moment: after a rename the view failed, `DROP` found
//! nothing depending on the configuration, a view made under another path
//! failed under the default one, and `pg_get_viewdef` / `pg_get_indexdef`
//! wrote the bare name even where the path no longer finds it, so a dump
//! could not be restored. Expected values are PostgreSQL 18.6's for the
//! same statements; each state is read again after the server is killed,
//! and after a checkpoint and another kill.

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};
use std::time::Instant;

const VIEWDEF: &str = "SELECT pg_get_viewdef('v'::regclass)";

fn viewdef(config: &str, from: &str) -> String {
    format!(
        " SELECT to_tsvector('{config}'::regconfig, t) AS tv,\n    \
         to_tsvector('english'::regconfig, t) AS e\n   FROM {from};"
    )
}

#[test]
fn a_view_and_an_index_follow_a_renamed_configuration() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TEXT SEARCH CONFIGURATION mys (COPY = simple)",
        "CREATE TABLE d (t text)",
        "INSERT INTO d VALUES ('hello world')",
        "CREATE VIEW v AS SELECT to_tsvector('mys', t) AS tv, to_tsvector('english', t) AS e \
         FROM d",
        "CREATE MATERIALIZED VIEW mv AS SELECT ts_headline('mys', t, 'hello'::tsquery) AS h \
         FROM d",
        "CREATE INDEX di ON d USING gin (to_tsvector('mys'::regconfig, t))",
        "ALTER TEXT SEARCH CONFIGURATION mys RENAME TO mys2",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(one(s, "SELECT tv FROM v"), "'hello':1 'world':2");
        assert_eq!(one(s, "SELECT h FROM mv"), "<b>hello</b> world");
        assert_eq!(one(s, VIEWDEF), viewdef("mys2", "d"));
        assert_eq!(
            one(s, "SELECT pg_get_indexdef('di'::regclass)"),
            "CREATE INDEX di ON public.d USING gin (to_tsvector('mys2'::regconfig, t))"
        );
        let (msg, detail) = err_detail(s, "DROP TEXT SEARCH CONFIGURATION mys2");
        assert_eq!(
            msg,
            "2BP01 cannot drop text search configuration mys2 because other objects depend on it"
        );
        assert_eq!(
            detail,
            "view v depends on text search configuration mys2\n\
             materialized view mv depends on text search configuration mys2\n\
             index di depends on text search configuration mys2"
        );
        ok(s, "SET search_path = ''");
        assert_eq!(
            one(s, "SELECT pg_get_viewdef('public.v'::regclass)"),
            viewdef("public.mys2", "public.d")
        );
        assert_eq!(
            one(s, "SELECT pg_get_indexdef('public.di'::regclass)"),
            "CREATE INDEX di ON public.d USING gin (to_tsvector('public.mys2'::regconfig, t))"
        );
        ok(s, "RESET search_path");
    });
    let mut s = crate::e2e_drop_column_920::reconnect(&dir);
    ok(&mut s, "CREATE SCHEMA s2");
    ok(&mut s, "ALTER TEXT SEARCH CONFIGURATION mys2 SET SCHEMA s2");
    assert_eq!(one(&mut s, VIEWDEF), viewdef("s2.mys2", "d"));
    assert_eq!(one(&mut s, "SELECT tv FROM v"), "'hello':1 'world':2");
    ok(&mut s, "SET search_path = s2, public");
    assert_eq!(one(&mut s, VIEWDEF), viewdef("mys2", "d"));
    // with `public` off the path the configuration is still written bare
    ok(&mut s, "SET search_path = s2");
    assert_eq!(
        one(&mut s, "SELECT pg_get_viewdef('public.v'::regclass)"),
        viewdef("mys2", "public.d")
    );
    assert_eq!(
        one(&mut s, "SELECT pg_get_indexdef('public.di'::regclass)"),
        "CREATE INDEX di ON public.d USING gin (to_tsvector('mys2'::regconfig, t))"
    );
    ok(&mut s, "RESET search_path");
    ok(&mut s, "DROP TEXT SEARCH CONFIGURATION s2.mys2 CASCADE");
    assert_eq!(
        one(
            &mut s,
            "SELECT count(*) FROM pg_class WHERE relname IN ('v', 'mv', 'di')"
        ),
        "0"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_view_reads_the_configuration_its_own_path_found() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE d (t text)",
        "INSERT INTO d VALUES ('hello world')",
        "CREATE SCHEMA ts",
        "CREATE TEXT SEARCH CONFIGURATION ts.c2 (COPY = simple)",
        "SET search_path = ts, public",
        "CREATE VIEW public.v2 AS SELECT to_tsvector('c2', t) AS tv FROM d",
        "RESET search_path",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(one(s, "SELECT tv FROM v2"), "'hello':1 'world':2");
        assert_eq!(
            one(s, "SELECT pg_get_viewdef('v2'::regclass)"),
            " SELECT to_tsvector('ts.c2'::regconfig, t) AS tv\n   FROM d;"
        );
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

/// The index's stored key names the configuration bound; a query naming it
/// by the bare name, or after a rename by the new one, still finds the
/// index. The same query with no index to use reads every row, so the
/// difference is two orders of magnitude.
#[test]
fn a_query_naming_the_configuration_still_finds_its_index() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TEXT SEARCH CONFIGURATION mys (COPY = simple)",
        "CREATE TABLE d (t text)",
        "INSERT INTO d SELECT 'hello world ' || g FROM generate_series(1, 20000) g",
        "CREATE INDEX dm ON d USING gin (to_tsvector('mys', t))",
    ] {
        ok(&mut s, sql);
    }
    let timed = |s: &mut std::net::TcpStream, sql: &str| {
        let t = Instant::now();
        assert_eq!(one(s, sql), "0");
        t.elapsed()
    };
    let scan = timed(
        &mut s,
        "SELECT count(*) FROM d WHERE to_tsvector(t) @@ 'zzz'::tsquery",
    );
    let bare = timed(
        &mut s,
        "SELECT count(*) FROM d WHERE to_tsvector('mys', t) @@ 'zzz'::tsquery",
    );
    ok(&mut s, "ALTER TEXT SEARCH CONFIGURATION mys RENAME TO mys2");
    let renamed = timed(
        &mut s,
        "SELECT count(*) FROM d WHERE to_tsvector('mys2'::regconfig, t) @@ 'zzz'::tsquery",
    );
    for seek in [bare, renamed] {
        assert!(seek * 20 < scan, "seek {seek:?} against scan {scan:?}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
