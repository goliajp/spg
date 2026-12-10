//! 9.2.0 — DROP VIEW reaches the SQL-standard routines whose bodies read
//! the view, and the routines calling those. They
//! were left behind reading a dropped view; RESTRICT named only the views
//! over it. Several views named are refused in one message, as PostgreSQL
//! 18.6 refuses them. Expected lines are PostgreSQL's, in its order.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

const HINT: &str = "HINT:  Use DROP ... CASCADE to drop the dependent objects too.";

fn seeded() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE t (a int)",
        "CREATE VIEW v1 AS SELECT a FROM t",
        "CREATE VIEW v2 AS SELECT a FROM t",
        "CREATE VIEW v3 AS SELECT a FROM v1",
        "CREATE VIEW keep AS SELECT a FROM t",
        "CREATE FUNCTION f1(x v1) RETURNS int LANGUAGE sql RETURN 1",
        "CREATE FUNCTION f2() RETURNS bigint LANGUAGE sql \
         BEGIN ATOMIC SELECT count(*) FROM public.v2; END",
        "CREATE FUNCTION f3() RETURNS bigint LANGUAGE sql BEGIN ATOMIC SELECT f2(); END",
        "CREATE FUNCTION r1() RETURNS bigint LANGUAGE sql \
         BEGIN ATOMIC SELECT count(*) FROM public.v1; END",
        "CREATE FUNCTION r2() RETURNS bigint LANGUAGE sql \
         BEGIN ATOMIC SELECT count(*) FROM public.keep; END",
        "CREATE FUNCTION g() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT 1; END",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    e
}

fn procs(e: &mut Engine) -> String {
    run(
        e,
        "SELECT string_agg(proname, ',' ORDER BY proname) FROM pg_proc \
         WHERE proname IN ('f1','f2','f3','r1','r2','g')",
    )
}

fn relations(e: &mut Engine) -> String {
    run(
        e,
        "SELECT string_agg(relname, ',' ORDER BY relname) FROM pg_class \
         WHERE relname IN ('v1','v2','v3','keep','t')",
    )
}

#[test]
fn routines_reading_a_dropped_view_hold_it_back() {
    let mut e = seeded();
    // the last view named first, each with the uses of its row type, then
    // its readers with what depends on them
    assert_eq!(
        run(&mut e, "DROP VIEW v1, v2"),
        format!(
            "ERROR:  2BP01: cannot drop desired object(s) because other objects depend on them\n\
             DETAIL:  function f2() depends on view v2\n\
             function f3() depends on function f2()\n\
             function f1(v1) depends on type v1\n\
             view v3 depends on view v1\n\
             function r1() depends on view v1\n{HINT}"
        )
    );
    let got = run(&mut e, "DROP VIEW v1");
    assert!(
        got.starts_with(
            "ERROR:  2BP01: cannot drop view v1 because other objects depend on it\nDETAIL:  "
        ),
        "{got}"
    );
    assert!(got.contains("function r1() depends on view v1"), "{got}");
    assert_eq!(
        run(&mut e, "DROP VIEW v2"),
        format!(
            "ERROR:  2BP01: cannot drop view v2 because other objects depend on it\n\
             DETAIL:  function f2() depends on view v2\n\
             function f3() depends on function f2()\n{HINT}"
        )
    );
    // a view named is none of the others' dependents
    let got = run(&mut e, "DROP VIEW v1, v3");
    assert!(!got.contains("view v3 depends"), "{got}");
    assert!(got.contains("function r1() depends on view v1"), "{got}");
    assert_eq!(procs(&mut e), "f1,f2,f3,g,r1,r2");
    assert_eq!(relations(&mut e), "keep,t,v1,v2,v3");
}

#[test]
fn cascade_takes_the_routines_reading_a_view() {
    let mut e = seeded();
    let _ = e.take_notices();
    assert_eq!(run(&mut e, "DROP VIEW v1, v2 CASCADE"), "");
    let notices: Vec<String> = e.take_notices().into_iter().map(|n| n.message).collect();
    assert_eq!(
        notices,
        [
            "drop cascades to 5 other objects\nDETAIL:  drop cascades to function f2()\n\
          drop cascades to function f3()\ndrop cascades to function f1(v1)\n\
          drop cascades to view v3\ndrop cascades to function r1()"
        ]
    );
    assert_eq!(procs(&mut e), "g,r2");
    assert_eq!(relations(&mut e), "keep,t");
}

#[test]
fn a_routine_returning_a_views_row_type_goes_with_it() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE t (a int)",
        "CREATE VIEW w1 AS SELECT a FROM t",
        "CREATE FUNCTION retw() RETURNS w1 LANGUAGE sql \
         BEGIN ATOMIC SELECT ROW(1)::public.w1; END",
        "CREATE FUNCTION rw() RETURNS bigint LANGUAGE sql \
         BEGIN ATOMIC SELECT count(*) FROM public.w1; END",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    assert_eq!(
        run(&mut e, "DROP VIEW w1"),
        format!(
            "ERROR:  2BP01: cannot drop view w1 because other objects depend on it\n\
             DETAIL:  function retw() depends on type w1\n\
             function rw() depends on view w1\n{HINT}"
        )
    );
    let _ = e.take_notices();
    assert_eq!(run(&mut e, "DROP VIEW w1 CASCADE"), "");
    let notices: Vec<String> = e.take_notices().into_iter().map(|n| n.message).collect();
    assert_eq!(
        notices,
        [
            "drop cascades to 2 other objects\nDETAIL:  drop cascades to function retw()\n\
          drop cascades to function rw()"
        ]
    );
    assert_eq!(
        run(
            &mut e,
            "SELECT count(*) FROM pg_proc WHERE proname IN ('retw', 'rw')"
        ),
        "0"
    );
}

#[test]
fn a_column_of_the_row_type_comes_first_then_the_readers_by_age() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE t (a int)",
        "CREATE VIEW v1 AS SELECT a FROM t",
        "CREATE FUNCTION r1() RETURNS bigint LANGUAGE sql \
         BEGIN ATOMIC SELECT count(*) FROM public.v1; END",
        "CREATE TABLE ut (c v1)",
        "CREATE VIEW v3 AS SELECT a FROM v1",
        "CREATE FUNCTION r3() RETURNS bigint LANGUAGE sql \
         BEGIN ATOMIC SELECT count(*) FROM public.v3; END",
        "CREATE FUNCTION k1() RETURNS bigint LANGUAGE sql BEGIN ATOMIC SELECT r1(); END",
        "CREATE FUNCTION pf(x v1) RETURNS int LANGUAGE sql RETURN 1",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    assert_eq!(
        run(&mut e, "DROP VIEW v1"),
        format!(
            "ERROR:  2BP01: cannot drop view v1 because other objects depend on it\n\
             DETAIL:  column c of table ut depends on type v1\n\
             function pf(v1) depends on type v1\n\
             function r1() depends on view v1\n\
             function k1() depends on function r1()\n\
             view v3 depends on view v1\n\
             function r3() depends on view v3\n{HINT}"
        )
    );
    let _ = e.take_notices();
    assert_eq!(run(&mut e, "DROP VIEW v1 CASCADE"), "");
    let notices: Vec<String> = e.take_notices().into_iter().map(|n| n.message).collect();
    assert_eq!(
        notices,
        [
            "drop cascades to 6 other objects\nDETAIL:  drop cascades to column c of table ut\n\
          drop cascades to function pf(v1)\ndrop cascades to function r1()\ndrop cascades to function k1()\n\
          drop cascades to view v3\ndrop cascades to function r3()"
        ]
    );
    assert_eq!(
        run(
            &mut e,
            "SELECT count(*) FROM pg_proc WHERE proname IN ('r1', 'r3', 'k1', 'pf')"
        ),
        "0"
    );
}

#[test]
fn a_routine_reading_the_view_and_taking_its_row_type_reads_it() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE t (a int)",
        "CREATE VIEW v1 AS SELECT a FROM t",
        "CREATE FUNCTION both1(x v1) RETURNS bigint LANGUAGE sql \
         BEGIN ATOMIC SELECT count(*) FROM public.v1; END",
        "CREATE FUNCTION both2() RETURNS v1 LANGUAGE sql \
         BEGIN ATOMIC SELECT v1 FROM public.v1 LIMIT 1; END",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    assert_eq!(
        run(&mut e, "DROP VIEW v1"),
        format!(
            "ERROR:  2BP01: cannot drop view v1 because other objects depend on it\n\
             DETAIL:  function both1(v1) depends on view v1\n\
             function both2() depends on view v1\n{HINT}"
        )
    );
    let _ = e.take_notices();
    assert_eq!(run(&mut e, "DROP VIEW v1 CASCADE"), "");
    let notices: Vec<String> = e.take_notices().into_iter().map(|n| n.message).collect();
    assert_eq!(
        notices,
        [
            "drop cascades to 2 other objects\nDETAIL:  drop cascades to function both1(v1)\n\
          drop cascades to function both2()"
        ]
    );
}

fn owned_view_and_readers() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE ROLE alice",
        "CREATE ROLE bob",
        "CREATE TABLE t (a int)",
        "CREATE VIEW v AS SELECT a FROM t",
        "ALTER VIEW v OWNER TO alice",
        "CREATE FUNCTION r1(x int, y text) RETURNS bigint LANGUAGE sql \
         BEGIN ATOMIC SELECT count(*) FROM public.v; END",
        "ALTER FUNCTION r1(int, text) OWNER TO alice",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    e
}

#[test]
fn drop_owned_takes_an_owned_view_and_the_owned_routines_reading_it() {
    let mut e = owned_view_and_readers();
    let _ = e.take_notices();
    assert_eq!(run(&mut e, "DROP OWNED BY alice"), "");
    assert!(e.take_notices().is_empty());
    assert_eq!(
        run(&mut e, "SELECT count(*) FROM pg_proc WHERE proname = 'r1'"),
        "0"
    );
    assert_eq!(
        run(&mut e, "SELECT count(*) FROM pg_class WHERE relname = 'v'"),
        "0"
    );
}

#[test]
fn drop_owned_refuses_a_routine_of_another_role_reading_an_owned_view() {
    let mut e = owned_view_and_readers();
    for sql in [
        "CREATE FUNCTION r2(x int) RETURNS bigint LANGUAGE sql \
         BEGIN ATOMIC SELECT count(*) FROM public.v; END",
        "ALTER FUNCTION r2(int) OWNER TO bob",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    assert_eq!(
        run(&mut e, "DROP OWNED BY alice"),
        format!(
            "ERROR:  2BP01: cannot drop desired object(s) because other objects depend on them\n\
             DETAIL:  function r2(integer) depends on view v\n{HINT}"
        )
    );
    assert_eq!(
        run(
            &mut e,
            "SELECT string_agg(proname, ',' ORDER BY proname) FROM pg_proc \
             WHERE proname IN ('r1', 'r2')"
        ),
        "r1,r2"
    );
    let _ = e.take_notices();
    assert_eq!(run(&mut e, "DROP OWNED BY alice CASCADE"), "");
    let notices: Vec<String> = e.take_notices().into_iter().map(|n| n.message).collect();
    assert_eq!(notices, ["drop cascades to function r2(integer)"]);
    assert_eq!(
        run(
            &mut e,
            "SELECT count(*) FROM pg_proc WHERE proname IN ('r1', 'r2')"
        ),
        "0"
    );
}

/// A temporary view is named by its key once bound, and with another
/// schema than `public` leading the path that key was looked up along the
/// path and found nothing: `view "__spg_temp_0__tv" does not exist`.
#[test]
fn a_temporary_view_drops_with_what_reads_it() {
    let mut e = Engine::new();
    e.execute("CREATE DATABASE made").unwrap();
    for db in ["postgres", "made"] {
        e.execute(&format!("SET spg.database = '{db}'")).unwrap();
        for sql in [
            "CREATE SCHEMA sx",
            "SET search_path = sx",
            "CREATE TABLE t (a int)",
            "INSERT INTO t VALUES (1), (2)",
            "CREATE TEMP VIEW tv AS SELECT a FROM t",
            "CREATE FUNCTION rf() RETURNS bigint LANGUAGE sql \
             BEGIN ATOMIC SELECT count(*) FROM tv; END",
            "CREATE FUNCTION rg() RETURNS bigint LANGUAGE sql BEGIN ATOMIC SELECT rf(); END",
            "CREATE TEMP VIEW tw AS SELECT a FROM tv",
            "CREATE FUNCTION keep() RETURNS bigint LANGUAGE sql \
             BEGIN ATOMIC SELECT count(*) FROM t; END",
        ] {
            assert_eq!(run(&mut e, sql), "", "{db}: {sql}");
        }
        assert_eq!(run(&mut e, "SELECT rf(), rg()"), "2|2", "{db}");
        assert_eq!(
            run(&mut e, "DROP VIEW tv"),
            format!(
                "ERROR:  2BP01: cannot drop view tv because other objects depend on it\n\
                 DETAIL:  function rf() depends on view tv\n\
                 function rg() depends on function rf()\n\
                 view tw depends on view tv\n{HINT}"
            ),
            "{db}"
        );
        assert_eq!(
            run(&mut e, "DROP VIEW tw, tv"),
            format!(
                "ERROR:  2BP01: cannot drop desired object(s) because other objects depend on them\n\
                 DETAIL:  function rf() depends on view tv\n\
                 function rg() depends on function rf()\n{HINT}"
            ),
            "{db}"
        );
        let _ = e.take_notices();
        assert_eq!(run(&mut e, "DROP VIEW tv CASCADE"), "", "{db}");
        let notices: Vec<String> = e.take_notices().into_iter().map(|n| n.message).collect();
        assert_eq!(
            notices,
            [
                "drop cascades to 3 other objects\nDETAIL:  drop cascades to function rf()\n\
                 drop cascades to function rg()\ndrop cascades to view tw"
            ],
            "{db}"
        );
        assert_eq!(
            run(
                &mut e,
                "SELECT string_agg(proname, ',' ORDER BY proname) FROM pg_proc \
                 WHERE proname IN ('rf', 'rg', 'keep')"
            ),
            "keep",
            "{db}"
        );
        assert_eq!(
            run(
                &mut e,
                "SELECT string_agg(relname, ',' ORDER BY relname) FROM pg_class \
                 WHERE relname IN ('t', 'tv', 'tw')"
            ),
            "t",
            "{db}"
        );
        assert_eq!(
            run(&mut e, "DROP VIEW tv"),
            "ERROR:  42P01: view \"tv\" does not exist",
            "{db}"
        );
        for sql in [
            "DROP VIEW IF EXISTS tv",
            "CREATE TEMP VIEW tv AS SELECT 2 AS a",
            "DROP VIEW tv",
        ] {
            assert_eq!(run(&mut e, sql), "", "{db}: {sql}");
        }
        assert_eq!(
            run(&mut e, "SELECT count(*) FROM pg_class WHERE relname = 'tv'"),
            "0",
            "{db}"
        );
        for sql in ["DROP SCHEMA sx CASCADE", "SET search_path = public"] {
            assert_eq!(run(&mut e, sql), "", "{db}: {sql}");
        }
    }
}

/// A temporary view dropped is off the session's list of its temporary
/// relations, as it was before it was made.
#[test]
fn a_dropped_temporary_view_leaves_the_session_list() {
    let mut e = Engine::new();
    assert!(e.reads_as_fresh_session());
    assert_eq!(run(&mut e, "CREATE TEMP VIEW tv AS SELECT 1 AS a"), "");
    assert!(!e.reads_as_fresh_session());
    assert_eq!(run(&mut e, "DROP VIEW tv"), "");
    assert!(e.reads_as_fresh_session());
}
