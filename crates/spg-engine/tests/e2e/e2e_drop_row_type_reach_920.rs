//! 9.2.0 — a drop reaching a view, named or held by a schema, takes the
//! uses of the view's row type, except a column of a table the statement
//! drops itself, which goes with the table unlisted. A temporary table's
//! column keeps its place among the uses of a type when another
//! connection's DDL transaction commits in between. Expected lines are
//! PostgreSQL 18.6's.

use crate::e2e_engine_handles_920::{root, write, write_in};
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

fn columns(e: &mut Engine, table: &str) -> String {
    let sql =
        format!("SELECT count(*) FROM information_schema.columns WHERE table_name = '{table}'");
    run(e, &sql)
}

const T_WITH_M: [&str; 3] = [
    "CREATE TABLE t (a int)",
    "CREATE MATERIALIZED VIEW m AS SELECT a FROM t",
    "ALTER TABLE t ADD COLUMN r m",
];

/// `t.r` of type m goes with t: it is neither listed nor taken first.
#[test]
fn a_column_of_the_dropped_table_using_a_reached_views_row_type_is_not_listed() {
    let mut e = engine(&T_WITH_M);
    assert_eq!(
        run(&mut e, "DROP TABLE t"),
        format!(
            "ERROR:  2BP01: cannot drop table t because other objects depend on it\n\
             DETAIL:  materialized view m depends on table t\n{HINT}"
        )
    );
    assert_eq!(run(&mut e, "DROP TABLE t CASCADE"), "");
    assert_eq!(notices(&mut e), ["drop cascades to materialized view m"]);
    assert_eq!(
        run(
            &mut e,
            "SELECT count(*) FROM pg_class WHERE relname IN ('t','m')"
        ),
        "0"
    );
}

#[test]
fn a_column_of_another_dropped_table_using_a_reached_views_row_type_is_not_listed() {
    let mut e = engine(&[
        "CREATE TABLE t (a int)",
        "CREATE MATERIALIZED VIEW m AS SELECT a FROM t",
        "CREATE TABLE rt (r m)",
    ]);
    assert_eq!(
        run(&mut e, "DROP TABLE t, rt"),
        format!(
            "ERROR:  2BP01: cannot drop desired object(s) because other objects depend on them\n\
             DETAIL:  materialized view m depends on table t\n{HINT}"
        )
    );
    assert_eq!(run(&mut e, "DROP TABLE t, rt CASCADE"), "");
    assert_eq!(notices(&mut e), ["drop cascades to materialized view m"]);
    let mut e = engine(&T_WITH_M);
    assert_eq!(run(&mut e, "CREATE TABLE rt (r m)"), "");
    assert_eq!(
        run(&mut e, "DROP TABLE t"),
        format!(
            "ERROR:  2BP01: cannot drop table t because other objects depend on it\n\
             DETAIL:  materialized view m depends on table t\n\
             column r of table rt depends on type m\n{HINT}"
        )
    );
    assert_eq!(run(&mut e, "DROP TABLE t, rt CASCADE"), "");
    assert_eq!(notices(&mut e), ["drop cascades to materialized view m"]);
    let left = "SELECT count(*) FROM pg_class WHERE relname IN ('t','m','rt')";
    assert_eq!(run(&mut e, left), "0");
}

#[test]
fn a_table_drop_through_a_view_takes_the_uses_of_its_row_type() {
    let mut e = engine(&[
        "CREATE TABLE t (a int)",
        "CREATE VIEW v AS SELECT a FROM t",
        "CREATE TABLE rt (r v)",
    ]);
    assert_eq!(
        run(&mut e, "DROP TABLE t"),
        format!(
            "ERROR:  2BP01: cannot drop table t because other objects depend on it\n\
             DETAIL:  view v depends on table t\n\
             column r of table rt depends on type v\n{HINT}"
        )
    );
    assert_eq!(run(&mut e, "DROP TABLE t CASCADE"), "");
    assert_eq!(
        notices(&mut e),
        [
            "drop cascades to 2 other objects\nDETAIL:  drop cascades to view v\n\
          drop cascades to column r of table rt"
        ]
    );
    assert_eq!(columns(&mut e, "rt"), "0");
    let mut e = engine(&[
        "CREATE TABLE t (a int)",
        "CREATE VIEW v AS SELECT a FROM t",
        "CREATE FUNCTION f0(x v) RETURNS int LANGUAGE sql RETURN 1",
        "CREATE FUNCTION f3(x v) RETURNS int LANGUAGE sql RETURN x.a",
    ]);
    assert_eq!(
        run(&mut e, "DROP TABLE t"),
        format!(
            "ERROR:  2BP01: cannot drop table t because other objects depend on it\n\
             DETAIL:  view v depends on table t\n\
             function f0(v) depends on type v\n\
             function f3(v) depends on view v\n{HINT}"
        )
    );
    assert_eq!(run(&mut e, "DROP TABLE t CASCADE"), "");
    assert_eq!(
        notices(&mut e),
        [
            "drop cascades to 3 other objects\nDETAIL:  drop cascades to view v\n\
          drop cascades to function f0(v)\ndrop cascades to function f3(v)"
        ]
    );
    let procs = "SELECT count(*) FROM pg_proc WHERE proname IN ('f0','f3')";
    assert_eq!(run(&mut e, procs), "0");
}

#[test]
fn a_schema_drop_takes_the_uses_of_the_row_types_it_holds() {
    let mut e = engine(&[
        "CREATE SCHEMA s",
        "CREATE TABLE s.t (a int)",
        "CREATE TABLE public.u (c s.t)",
    ]);
    assert_eq!(
        run(&mut e, "DROP SCHEMA s"),
        format!(
            "ERROR:  2BP01: cannot drop schema s because other objects depend on it\n\
             DETAIL:  table s.t depends on schema s\n\
             column c of table u depends on type s.t\n{HINT}"
        )
    );
    assert_eq!(run(&mut e, "DROP SCHEMA s CASCADE"), "");
    assert_eq!(
        notices(&mut e),
        [
            "drop cascades to 2 other objects\nDETAIL:  drop cascades to table s.t\n\
          drop cascades to column c of table u"
        ]
    );
    assert_eq!(columns(&mut e, "u"), "0");
    let mut e = engine(&[
        "CREATE SCHEMA s",
        "CREATE TABLE s.t (a int)",
        "CREATE VIEW s.v AS SELECT a FROM s.t",
        "CREATE FUNCTION public.g(x s.v) RETURNS int LANGUAGE sql RETURN 1",
    ]);
    assert_eq!(
        run(&mut e, "DROP SCHEMA s"),
        format!(
            "ERROR:  2BP01: cannot drop schema s because other objects depend on it\n\
             DETAIL:  table s.t depends on schema s\n\
             view s.v depends on schema s\n\
             function g(s.v) depends on type s.v\n{HINT}"
        )
    );
    assert_eq!(run(&mut e, "DROP SCHEMA s CASCADE"), "");
    assert_eq!(
        notices(&mut e),
        [
            "drop cascades to 3 other objects\nDETAIL:  drop cascades to table s.t\n\
          drop cascades to view s.v\ndrop cascades to function g(s.v)"
        ]
    );
    assert_eq!(
        run(&mut e, "SELECT count(*) FROM pg_proc WHERE proname = 'g'"),
        "0"
    );
}

/// B makes a temporary table and a function while A's DDL transaction is
/// open; A's commit keeps where B's temporary table was made.
#[test]
fn a_temporary_tables_place_survives_another_connections_ddl_commit() {
    let mut r = root();
    // as the server runs: a DDL transaction's COMMIT merges the registries
    r.set_mvcc_inplace(true);
    let mut a = r.connect();
    let mut b = r.connect();
    write(&mut a, "CREATE TYPE ct AS (a int)");
    write(&mut a, "CREATE TABLE gone (a int)");
    let ta = a.alloc_tx_id();
    write_in(&mut a, ta, "BEGIN").unwrap();
    // a number of the committed catalog's goes, so the registries merge
    // three ways
    write_in(&mut a, ta, "DROP TABLE gone").unwrap();
    write_in(&mut a, ta, "CREATE TABLE other (a int)").unwrap();
    write(&mut b, "CREATE TEMP TABLE tt (r ct)");
    write(
        &mut b,
        "CREATE FUNCTION h(x ct) RETURNS int LANGUAGE sql RETURN 1",
    );
    write_in(&mut a, ta, "COMMIT").unwrap();
    let mut s = b.enter_write();
    assert_eq!(
        run(&mut s, "DROP TYPE ct"),
        format!(
            "ERROR:  2BP01: cannot drop type ct because other objects depend on it\n\
             DETAIL:  column r of table tt depends on type ct\n\
             function h(ct) depends on type ct\n{HINT}"
        )
    );
}
