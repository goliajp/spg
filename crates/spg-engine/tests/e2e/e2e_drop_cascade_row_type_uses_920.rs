//! 9.2.0 — what uses a relation's row type, reached by a DROP that does
//! not name the relation. DROP TABLE or DROP FUNCTION cascading through a
//! materialized view lists and takes the uses of its row type, a column
//! of another table and a routine taking it whose body reads no column,
//! as DROP MATERIALIZED VIEW does. A routine reading a column of a table's
//! row type depends on the table, not its type; a FROM item's alias of the
//! parameter's name hides the parameter. The uses of a type come in the
//! order they were made, a temporary table's too. Expected lines are
//! PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

const HINT: &str = "HINT:  Use DROP ... CASCADE to drop the dependent objects too.";

fn engine(sql: &[&str]) -> Engine {
    let mut e = Engine::new();
    for s in sql {
        assert_eq!(run(&mut e, s), "", "{s}");
    }
    e
}

fn notices(e: &mut Engine) -> Vec<String> {
    e.take_notices().into_iter().map(|n| n.message).collect()
}

#[test]
fn a_table_drop_through_a_materialized_view_takes_the_uses_of_its_row_type() {
    let mut e = engine(&[
        "CREATE TABLE t (a int)",
        "CREATE MATERIALIZED VIEW m AS SELECT a FROM t",
        "CREATE FUNCTION f0(x m) RETURNS int LANGUAGE sql RETURN 1",
        "CREATE FUNCTION f3(x m) RETURNS int LANGUAGE sql RETURN x.a",
        "CREATE FUNCTION f5(x m) RETURNS int LANGUAGE sql AS 'SELECT x.a'",
        "CREATE TABLE rt (k int, r m)",
    ]);
    assert_eq!(
        run(&mut e, "DROP TABLE t"),
        format!(
            "ERROR:  2BP01: cannot drop table t because other objects depend on it\n\
             DETAIL:  materialized view m depends on table t\n\
             function f0(m) depends on type m\n\
             function f5(m) depends on type m\n\
             column r of table rt depends on type m\n\
             function f3(m) depends on materialized view m\n{HINT}"
        )
    );
    assert_eq!(run(&mut e, "DROP TABLE t CASCADE"), "");
    assert_eq!(
        notices(&mut e),
        [
            "drop cascades to 5 other objects\nDETAIL:  drop cascades to materialized view m\n\
             drop cascades to function f0(m)\ndrop cascades to function f5(m)\n\
             drop cascades to column r of table rt\ndrop cascades to function f3(m)"
        ]
    );
    let procs = "SELECT count(*) FROM pg_proc WHERE proname IN ('f0','f3','f5')";
    assert_eq!(run(&mut e, procs), "0");
    let columns = "SELECT column_name FROM information_schema.columns \
                   WHERE table_name = 'rt' ORDER BY ordinal_position";
    assert_eq!(run(&mut e, columns), "k");
}

#[test]
fn a_function_drop_through_a_materialized_view_takes_the_uses_of_its_row_type() {
    let mut e = engine(&[
        "CREATE FUNCTION g() RETURNS int LANGUAGE sql RETURN 1",
        "CREATE MATERIALIZED VIEW m2 AS SELECT g() AS a",
        "CREATE FUNCTION f0(x m2) RETURNS int LANGUAGE sql RETURN 1",
        "CREATE FUNCTION f3(x m2) RETURNS int LANGUAGE sql RETURN x.a",
    ]);
    assert_eq!(
        run(&mut e, "DROP FUNCTION g()"),
        format!(
            "ERROR:  2BP01: cannot drop function g() because other objects depend on it\n\
             DETAIL:  materialized view m2 depends on function g()\n\
             function f0(m2) depends on type m2\n\
             function f3(m2) depends on materialized view m2\n{HINT}"
        )
    );
    assert_eq!(run(&mut e, "DROP FUNCTION g() CASCADE"), "");
    assert_eq!(
        notices(&mut e),
        [
            "drop cascades to 3 other objects\nDETAIL:  drop cascades to materialized view m2\n\
             drop cascades to function f0(m2)\ndrop cascades to function f3(m2)"
        ]
    );
    let procs = "SELECT count(*) FROM pg_proc WHERE proname IN ('f0','f3')";
    assert_eq!(run(&mut e, procs), "0");
}

#[test]
fn a_table_drop_lists_a_routine_reading_a_column_of_its_row_type_under_the_table() {
    let mut e = engine(&[
        "CREATE TABLE t (a int)",
        "CREATE FUNCTION f0(x t) RETURNS int LANGUAGE sql RETURN 1",
        "CREATE FUNCTION f3(x t) RETURNS int LANGUAGE sql RETURN x.a",
        "CREATE FUNCTION f4(x t) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT x.a; END",
        "CREATE VIEW v1 AS SELECT a FROM t",
        "CREATE TABLE rt2 (k int, r t)",
    ]);
    assert_eq!(
        run(&mut e, "DROP TABLE t"),
        format!(
            "ERROR:  2BP01: cannot drop table t because other objects depend on it\n\
             DETAIL:  function f0(t) depends on type t\n\
             column r of table rt2 depends on type t\n\
             function f3(t) depends on table t\n\
             function f4(t) depends on table t\n\
             view v1 depends on table t\n{HINT}"
        )
    );
    assert_eq!(run(&mut e, "DROP TABLE t CASCADE"), "");
    assert_eq!(
        notices(&mut e),
        [
            "drop cascades to 5 other objects\nDETAIL:  drop cascades to function f0(t)\n\
             drop cascades to column r of table rt2\ndrop cascades to function f3(t)\n\
             drop cascades to function f4(t)\ndrop cascades to view v1"
        ]
    );
    let procs = "SELECT count(*) FROM pg_proc WHERE proname IN ('f0','f3','f4')";
    assert_eq!(run(&mut e, procs), "0");
}

/// `x.a` names the FROM item `x`, not the parameter `x`.
#[test]
fn an_alias_of_the_parameters_name_hides_the_parameter() {
    let mut e = engine(&[
        "CREATE TABLE t (a int)",
        "CREATE TABLE u (a int)",
        "CREATE FUNCTION f6(x u) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT x.a FROM t x; END",
        "CREATE FUNCTION f7(x t) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT x.a FROM u x; END",
    ]);
    assert_eq!(
        run(&mut e, "DROP TABLE u"),
        format!(
            "ERROR:  2BP01: cannot drop table u because other objects depend on it\n\
             DETAIL:  function f6(u) depends on type u\n\
             function f7(t) depends on table u\n{HINT}"
        )
    );
    assert_eq!(
        run(&mut e, "DROP TABLE t"),
        format!(
            "ERROR:  2BP01: cannot drop table t because other objects depend on it\n\
             DETAIL:  function f7(t) depends on type t\n\
             function f6(u) depends on table t\n{HINT}"
        )
    );
}

/// A temporary table's column comes where it was made among the rest.
#[test]
fn a_type_drop_lists_a_temporary_tables_column_in_the_order_it_was_made() {
    let mut e = engine(&[
        "CREATE TYPE ct AS (a int)",
        "CREATE TEMP TABLE tt (r ct)",
        "CREATE FUNCTION h(x ct) RETURNS int LANGUAGE sql RETURN 1",
    ]);
    assert_eq!(
        run(&mut e, "DROP TYPE ct"),
        format!(
            "ERROR:  2BP01: cannot drop type ct because other objects depend on it\n\
             DETAIL:  column r of table tt depends on type ct\n\
             function h(ct) depends on type ct\n{HINT}"
        )
    );
    for sql in [
        "CREATE TABLE pt (r ct)",
        "CREATE TEMP TABLE tt2 (r ct[])",
        "CREATE FUNCTION h2(x ct[]) RETURNS int LANGUAGE sql RETURN 1",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    assert_eq!(
        run(&mut e, "DROP TYPE ct"),
        format!(
            "ERROR:  2BP01: cannot drop type ct because other objects depend on it\n\
             DETAIL:  column r of table tt2 depends on type ct[]\n\
             function h2(ct[]) depends on type ct[]\n\
             column r of table tt depends on type ct\n\
             function h(ct) depends on type ct\n\
             column r of table pt depends on type ct\n{HINT}"
        )
    );
    assert_eq!(run(&mut e, "DROP TYPE ct CASCADE"), "");
    assert_eq!(
        notices(&mut e),
        [
            "drop cascades to 5 other objects\nDETAIL:  drop cascades to column r of table tt2\n\
             drop cascades to function h2(ct[])\ndrop cascades to column r of table tt\n\
             drop cascades to function h(ct)\ndrop cascades to column r of table pt"
        ]
    );
}
