//! 9.2.0 — DROP MATERIALIZED VIEW reaches what depends on the view, as
//! DROP VIEW does: the views and materialized views over it, the
//! SQL-standard routines whose bodies read it with the routines calling
//! those, and the uses of its row type. It dropped the view alone and
//! left them reading a dropped relation, and CASCADE was read and
//! ignored. Expected lines are PostgreSQL 18.6's, in its order.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

const HINT: &str = "HINT:  Use DROP ... CASCADE to drop the dependent objects too.";
const RELS: &str = "SELECT string_agg(relname, ',' ORDER BY relname) FROM pg_class \
                    WHERE relname IN ('t','m','mm','v1','v2','m2','vmm','rt')";

fn seeded() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE t (a int)",
        "INSERT INTO t VALUES (1), (2)",
        "CREATE MATERIALIZED VIEW m AS SELECT a FROM t",
        "CREATE MATERIALIZED VIEW mm AS SELECT a FROM t",
        "CREATE VIEW v1 AS SELECT a FROM m",
        "CREATE VIEW v2 AS SELECT a FROM v1",
        "CREATE MATERIALIZED VIEW m2 AS SELECT a FROM m",
        "CREATE VIEW vmm AS SELECT a FROM mm",
        "CREATE TABLE rt (k int, r m)",
        "CREATE FUNCTION f0(x m) RETURNS int LANGUAGE sql RETURN 1",
        "CREATE FUNCTION f1() RETURNS bigint LANGUAGE sql \
         BEGIN ATOMIC SELECT count(*) FROM public.m; END",
        "CREATE FUNCTION f2() RETURNS bigint LANGUAGE sql BEGIN ATOMIC SELECT f1(); END",
        "CREATE FUNCTION g() RETURNS bigint LANGUAGE sql \
         BEGIN ATOMIC SELECT count(*) FROM public.t; END",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    e
}

const ON_M: &str = "column r of table rt depends on type m\n\
                    function f0(m) depends on type m\n\
                    view v1 depends on materialized view m\n\
                    view v2 depends on view v1\n\
                    materialized view m2 depends on materialized view m\n\
                    function f1() depends on materialized view m\n\
                    function f2() depends on function f1()";

#[test]
fn a_materialized_view_drop_is_held_back_by_what_depends_on_it() {
    let mut e = seeded();
    let refused = format!(
        "ERROR:  2BP01: cannot drop materialized view m because other objects depend on it\n\
         DETAIL:  {ON_M}\n{HINT}"
    );
    assert_eq!(run(&mut e, "DROP MATERIALIZED VIEW m"), refused);
    assert_eq!(run(&mut e, "DROP MATERIALIZED VIEW m RESTRICT"), refused);
    assert_eq!(
        run(&mut e, "DROP MATERIALIZED VIEW m, mm"),
        format!(
            "ERROR:  2BP01: cannot drop desired object(s) because other objects depend on them\n\
             DETAIL:  view vmm depends on materialized view mm\n{ON_M}\n{HINT}"
        )
    );
    assert_eq!(
        run(&mut e, "DROP MATERIALIZED VIEW IF EXISTS nosuch, mm"),
        format!(
            "ERROR:  2BP01: cannot drop materialized view mm because other objects depend on it\n\
             DETAIL:  view vmm depends on materialized view mm\n{HINT}"
        )
    );
    let notices: Vec<String> = e.take_notices().into_iter().map(|n| n.message).collect();
    assert_eq!(
        notices,
        ["materialized view \"nosuch\" does not exist, skipping"]
    );
    // nothing depends on m2
    assert_eq!(run(&mut e, "DROP MATERIALIZED VIEW m2"), "");
    assert_eq!(run(&mut e, RELS), "m,mm,rt,t,v1,v2,vmm");
}

#[test]
fn a_materialized_view_drop_cascades_to_what_depends_on_it() {
    let mut e = seeded();
    assert_eq!(run(&mut e, "DROP MATERIALIZED VIEW m, mm CASCADE"), "");
    let notices: Vec<String> = e.take_notices().into_iter().map(|n| n.message).collect();
    assert_eq!(
        notices,
        [
            "drop cascades to 8 other objects\nDETAIL:  drop cascades to view vmm\n\
             drop cascades to column r of table rt\ndrop cascades to function f0(m)\n\
             drop cascades to view v1\ndrop cascades to view v2\n\
             drop cascades to materialized view m2\n\
             drop cascades to function f1()\ndrop cascades to function f2()"
        ]
    );
    assert_eq!(run(&mut e, RELS), "rt,t");
    assert_eq!(
        run(
            &mut e,
            "SELECT string_agg(proname, ',' ORDER BY proname) FROM pg_proc \
             WHERE proname IN ('f0','f1','f2','g')"
        ),
        "g"
    );
    assert_eq!(
        run(
            &mut e,
            "SELECT string_agg(attname, ',' ORDER BY attnum) FROM pg_attribute \
             WHERE attrelid = 'rt'::regclass AND attnum > 0 AND NOT attisdropped"
        ),
        "k"
    );
    assert_eq!(run(&mut e, "SELECT g()"), "2");
}

fn rows_after(steps: &[&str], read: &str) -> String {
    let mut e = Engine::new();
    for sql in steps {
        run(&mut e, sql);
    }
    run(&mut e, read)
}

/// A materialized view a CASCADE takes leaves no change tracking behind:
/// one created later under its name is refreshed from its own query
/// alone, not also from rows written to what the dropped one read.
#[test]
fn a_cascaded_materialized_view_leaves_no_maintenance_behind() {
    // through DROP MATERIALIZED VIEW … CASCADE
    let by_matview = rows_after(
        &[
            "CREATE TABLE t (a int)",
            "INSERT INTO t VALUES (1), (2)",
            "CREATE MATERIALIZED VIEW m AS SELECT a FROM t",
            "CREATE MATERIALIZED VIEW m2 AS SELECT a FROM m",
            "REFRESH MATERIALIZED VIEW m2",
            "DROP MATERIALIZED VIEW m CASCADE",
            "CREATE TABLE m (a int)",
            "INSERT INTO m VALUES (99)",
            "CREATE MATERIALIZED VIEW m2 AS SELECT a FROM t",
            "INSERT INTO t VALUES (3)",
            "REFRESH MATERIALIZED VIEW m2",
        ],
        "SELECT string_agg(a::text, ',' ORDER BY a) FROM m2",
    );
    // through DROP TABLE … CASCADE
    let by_table = rows_after(
        &[
            "CREATE TABLE b (a int)",
            "INSERT INTO b VALUES (1), (2)",
            "CREATE MATERIALIZED VIEW mb AS SELECT a FROM b",
            "REFRESH MATERIALIZED VIEW mb",
            "DROP TABLE b CASCADE",
            "CREATE TABLE b (a int)",
            "INSERT INTO b VALUES (99)",
            "CREATE TABLE c (a int)",
            "CREATE MATERIALIZED VIEW mb AS SELECT a FROM c",
            "INSERT INTO c VALUES (3)",
            "REFRESH MATERIALIZED VIEW mb",
        ],
        "SELECT string_agg(a::text, ',' ORDER BY a) FROM mb",
    );
    assert_eq!([by_matview.as_str(), by_table.as_str()], ["1,2,3", "3"]);
}

/// What a run of `steps` printed that was not plain success, then what
/// `read` gives: a refused step, such as a 42P07 for a name a dropped
/// view still holds, shows up ahead of the rows.
fn printed_after(steps: &[&str], read: &str) -> Vec<String> {
    let mut e = Engine::new();
    let mut out: Vec<String> = steps
        .iter()
        .map(|sql| run(&mut e, sql))
        .filter(|o| !o.is_empty())
        .collect();
    out.push(run(&mut e, read));
    out
}

/// A materialized view taken by DROP SEQUENCE … CASCADE, DROP SCHEMA …
/// CASCADE or DROP DATABASE leaves no change tracking and no
/// registration behind: the name can be used again, and a view made
/// under it is refreshed from its own query alone.
#[test]
fn a_matview_taken_with_its_sequence_schema_or_database_leaves_nothing_behind() {
    // mm2 reads mm, which reads s: the cascade takes both, and mm2 is
    // the one with a refresh behind it
    let by_sequence = printed_after(
        &[
            "CREATE SEQUENCE s",
            "CREATE MATERIALIZED VIEW mm AS SELECT last_value FROM s",
            "CREATE MATERIALIZED VIEW mm2 AS SELECT last_value FROM mm",
            "REFRESH MATERIALIZED VIEW mm2",
            "DROP SEQUENCE s CASCADE",
            "CREATE TABLE mm (last_value bigint)",
            "INSERT INTO mm VALUES (99)",
            "CREATE TABLE c (last_value bigint)",
            "CREATE MATERIALIZED VIEW mm2 AS SELECT last_value FROM c",
            "INSERT INTO c VALUES (3)",
            "REFRESH MATERIALIZED VIEW mm2",
        ],
        "SELECT string_agg(last_value::text, ',' ORDER BY last_value) FROM mm2",
    );
    let by_schema = printed_after(
        &[
            "CREATE SCHEMA sc",
            "CREATE TABLE sc.t (a int)",
            "INSERT INTO sc.t VALUES (1)",
            "CREATE MATERIALIZED VIEW sc.m AS SELECT a FROM sc.t",
            "REFRESH MATERIALIZED VIEW sc.m",
            "INSERT INTO sc.t VALUES (2)",
            "DROP SCHEMA sc CASCADE",
            "CREATE SCHEMA sc",
            "CREATE TABLE sc.t (a int)",
            "INSERT INTO sc.t VALUES (99)",
            "CREATE MATERIALIZED VIEW sc.m AS SELECT a FROM sc.t",
            "INSERT INTO sc.t VALUES (98)",
            "REFRESH MATERIALIZED VIEW sc.m",
        ],
        "SELECT string_agg(a::text, ',' ORDER BY a) FROM sc.m",
    );
    let by_database = printed_after(
        &[
            "CREATE DATABASE r",
            "SET spg.database = 'r'",
            "CREATE TABLE t (a int)",
            "INSERT INTO t VALUES (1)",
            "CREATE MATERIALIZED VIEW m AS SELECT a FROM t",
            "REFRESH MATERIALIZED VIEW m",
            "INSERT INTO t VALUES (2)",
            "SET spg.database = 'postgres'",
            "DROP DATABASE r",
            "CREATE DATABASE r",
            "SET spg.database = 'r'",
            "CREATE TABLE t (a int)",
            "INSERT INTO t VALUES (99)",
            "CREATE MATERIALIZED VIEW m AS SELECT a FROM t",
            "INSERT INTO t VALUES (98)",
            "REFRESH MATERIALIZED VIEW m",
        ],
        "SELECT string_agg(a::text, ',' ORDER BY a) FROM m",
    );
    assert_eq!(
        [by_sequence, by_schema, by_database],
        [vec!["3"], vec!["98,99"], vec!["98,99"]]
    );
}
