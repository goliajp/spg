//! 9.2.0 — a SQL-standard routine whose body reads a column of its
//! row-type parameter (`RETURN x.a`) depends on the view itself, not only
//! on its row type: DROP VIEW and DROP MATERIALIZED VIEW list it with what
//! reads the view, after the uses of the row type, which come in the order
//! they were made. A body naming no column, or a string body, still
//! depends on the type alone. Expected lines are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

const HINT: &str = "HINT:  Use DROP ... CASCADE to drop the dependent objects too.";
const PROCS: &str = "SELECT count(*) FROM pg_proc WHERE proname IN ('f0','f3','f4','f5')";

fn seeded(kind: &str, view: &str) -> Engine {
    let mut e = Engine::new();
    let made = format!("CREATE {kind} {view} AS SELECT a FROM t");
    let functions = [
        format!("CREATE FUNCTION f0(x {view}) RETURNS int LANGUAGE sql RETURN 1"),
        format!("CREATE FUNCTION f3(x {view}) RETURNS int LANGUAGE sql RETURN x.a"),
        format!(
            "CREATE FUNCTION f4(x {view}) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT x.a; END"
        ),
        format!("CREATE FUNCTION f5(x {view}) RETURNS int LANGUAGE sql AS 'SELECT x.a'"),
    ];
    let reader = format!("CREATE VIEW v1 AS SELECT a FROM {view}");
    let table = format!("CREATE TABLE rt (k int, r {view})");
    let all = [String::from("CREATE TABLE t (a int)"), made, reader];
    for sql in all.iter().chain(&functions).chain([&table]) {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    e
}

#[test]
fn a_materialized_view_drop_lists_a_routine_reading_a_column_of_its_row_type() {
    let mut e = seeded("MATERIALIZED VIEW", "m");
    assert_eq!(
        run(&mut e, "DROP MATERIALIZED VIEW m"),
        format!(
            "ERROR:  2BP01: cannot drop materialized view m because other objects depend on it\n\
             DETAIL:  function f0(m) depends on type m\n\
             function f5(m) depends on type m\n\
             column r of table rt depends on type m\n\
             view v1 depends on materialized view m\n\
             function f3(m) depends on materialized view m\n\
             function f4(m) depends on materialized view m\n{HINT}"
        )
    );
    assert_eq!(run(&mut e, "DROP MATERIALIZED VIEW m CASCADE"), "");
    let notices: Vec<String> = e.take_notices().into_iter().map(|n| n.message).collect();
    assert_eq!(
        notices,
        [
            "drop cascades to 6 other objects\nDETAIL:  drop cascades to function f0(m)\n\
             drop cascades to function f5(m)\ndrop cascades to column r of table rt\n\
             drop cascades to view v1\ndrop cascades to function f3(m)\n\
             drop cascades to function f4(m)"
        ]
    );
    assert_eq!(run(&mut e, PROCS), "0");
}

#[test]
fn a_view_drop_lists_a_routine_reading_a_column_of_its_row_type() {
    let mut e = seeded("VIEW", "v");
    assert_eq!(
        run(&mut e, "DROP VIEW v"),
        format!(
            "ERROR:  2BP01: cannot drop view v because other objects depend on it\n\
             DETAIL:  function f0(v) depends on type v\n\
             function f5(v) depends on type v\n\
             column r of table rt depends on type v\n\
             view v1 depends on view v\n\
             function f3(v) depends on view v\n\
             function f4(v) depends on view v\n{HINT}"
        )
    );
    assert_eq!(run(&mut e, "DROP VIEW v CASCADE"), "");
    let notices: Vec<String> = e.take_notices().into_iter().map(|n| n.message).collect();
    assert_eq!(
        notices,
        [
            "drop cascades to 6 other objects\nDETAIL:  drop cascades to function f0(v)\n\
             drop cascades to function f5(v)\ndrop cascades to column r of table rt\n\
             drop cascades to view v1\ndrop cascades to function f3(v)\n\
             drop cascades to function f4(v)"
        ]
    );
    assert_eq!(run(&mut e, PROCS), "0");
}

/// The uses of a type, a composite one's too, come in the order they
/// were made, whatever their kind; those of its array come first.
#[test]
fn a_type_drop_lists_its_uses_in_the_order_they_were_made() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TYPE ct AS (a int)",
        "CREATE FUNCTION h0(x ct) RETURNS int LANGUAGE sql RETURN 1",
        "CREATE TABLE ht (r ct)",
        "CREATE FUNCTION h1(x ct[]) RETURNS int LANGUAGE sql RETURN 1",
        "CREATE DOMAIN dct AS ct",
        "CREATE FUNCTION h2(x ct, y dct) RETURNS int LANGUAGE sql RETURN 1",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    assert_eq!(
        run(&mut e, "DROP TYPE ct"),
        format!(
            "ERROR:  2BP01: cannot drop type ct because other objects depend on it\n\
             DETAIL:  function h1(ct[]) depends on type ct[]\n\
             function h0(ct) depends on type ct\n\
             column r of table ht depends on type ct\n\
             type dct depends on type ct\n\
             function h2(ct,dct) depends on type ct\n{HINT}"
        )
    );
}
