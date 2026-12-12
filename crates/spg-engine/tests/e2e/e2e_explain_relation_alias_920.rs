//! 9.2.0 — EXPLAIN prints a relation's alias only when it differs from
//! the relation's name, as PostgreSQL 18.6 does. `s2.u u` printed
//! `Seq Scan on u u`; a DELETE dropped its alias before the scan, so
//! `where u.v = 99` no longer reached the primary key and the plan read
//! `Seq Scan` with a `Filter`; an aliased UPDATE or DELETE printed its
//! alias neither on the head nor on the scan. Expected plans are
//! PostgreSQL 18.6 output.

use spg_engine::{Engine, QueryResult};

fn engine() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "create schema s2",
        "create table t (v int primary key, w text)",
        "create table s2.u (v int primary key)",
        "insert into t values (1, 'a'), (2, 'b')",
        "insert into s2.u values (20), (2)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    e
}

fn plan(e: &mut Engine, sql: &str) -> Vec<String> {
    match e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}")) {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| spg_engine::eval::value_to_text(&r.values[0]))
            .collect(),
        other => panic!("{sql}: {other:?}"),
    }
}

#[test]
fn an_alias_that_repeats_the_name_is_left_out() {
    let mut e = engine();
    assert_eq!(
        plan(&mut e, "explain (costs off) select * from s2.u u"),
        ["Seq Scan on u"]
    );
    assert_eq!(
        plan(&mut e, "explain (costs off) select * from t t"),
        ["Seq Scan on t"]
    );
}

#[test]
fn an_alias_that_differs_is_printed() {
    let mut e = engine();
    assert_eq!(
        plan(&mut e, "explain (costs off) select * from s2.u x"),
        ["Seq Scan on u x"]
    );
}

#[test]
fn a_delete_under_its_own_name_keys_on_the_index() {
    let mut e = engine();
    assert_eq!(
        plan(
            &mut e,
            "explain (costs off) delete from s2.u u where u.v = 99"
        ),
        [
            "Delete on u",
            "  ->  Index Scan using u_pkey on u",
            "        Index Cond: (v = 99)",
        ]
    );
}

#[test]
fn a_write_names_its_alias_on_the_head_and_the_scan() {
    let mut e = engine();
    assert_eq!(
        plan(
            &mut e,
            "explain (costs off) update s2.u x set v = 1 where x.v = 99"
        ),
        [
            "Update on u x",
            "  ->  Index Scan using u_pkey on u x",
            "        Index Cond: (v = 99)",
        ]
    );
    assert_eq!(
        plan(&mut e, "explain (costs off) delete from t x"),
        ["Delete on t x", "  ->  Seq Scan on t x"]
    );
}

#[test]
fn an_ordered_index_walk_leaves_out_an_alias_that_repeats_the_name() {
    let mut e = engine();
    for (sql, scan) in [
        (
            "explain (costs off) select * from t t order by v limit 1",
            "  ->  Index Scan using t_pkey on t",
        ),
        (
            "explain (costs off) select * from t x order by v limit 1",
            "  ->  Index Scan using t_pkey on t x",
        ),
    ] {
        // PG's own walk prints no `Order By:` line, so only the head and
        // the scan's line are compared
        assert_eq!(plan(&mut e, sql)[..2], ["Limit", scan], "{sql}");
    }
}
