//! 9.2.0 — an UPDATE or a DELETE under an alias seeks the index its
//! EXPLAIN shows. `delete from t x where x.id = 5` planned
//! `Index Scan using t_pkey on t x`, but the executor matched the WHERE's
//! qualifier against the table's name, so `x.id` reached no index and the
//! statement walked every row. `seq_scan` in `pg_stat_user_tables` is the
//! engine's own count of those walks.

use spg_engine::{Engine, QueryResult};

fn engine() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "create schema s2",
        "create table t (id int primary key, g int)",
        "create table s2.u (id int primary key, g int)",
        "insert into t select i, i % 7 from generate_series(1, 100) i",
        "insert into s2.u select i, i % 7 from generate_series(1, 100) i",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    e
}

fn one(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}")) {
        QueryResult::Rows { rows, .. } => spg_engine::eval::value_to_text(&rows[0].values[0]),
        other => panic!("{sql}: {other:?}"),
    }
}

/// How many times `sql` walked relation `rel`, and what `count(*)` and
/// `sum(g)` over the table read afterwards.
fn walks(e: &mut Engine, rel: &str, sql: &str) -> (i64, String) {
    let q = format!("select seq_scan from pg_stat_user_tables where relname = '{rel}'");
    let before: i64 = one(e, &q).parse().unwrap();
    e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    let after: i64 = one(e, &q).parse().unwrap();
    let table = if rel == "u" { "s2.u" } else { "t" };
    let state = one(e, &format!("select count(*) || '/' || sum(g) from {table}"));
    (after - before, state)
}

#[test]
fn an_aliased_delete_reads_one_row_through_the_key() {
    let mut e = engine();
    assert_eq!(
        walks(&mut e, "t", "delete from t x where x.id = 5"),
        (0, String::from("99/292"))
    );
    assert_eq!(
        walks(&mut e, "u", "delete from s2.u x where x.id = 5"),
        (0, String::from("99/292"))
    );
}

#[test]
fn an_aliased_update_reads_one_row_through_the_key() {
    let mut e = engine();
    assert_eq!(
        walks(&mut e, "t", "update t x set g = 100 where x.id = 6"),
        (0, String::from("100/391"))
    );
    assert_eq!(
        walks(&mut e, "u", "update s2.u x set g = 100 where x.id = 6"),
        (0, String::from("100/391"))
    );
}

#[test]
fn an_aliased_write_on_an_unindexed_column_still_walks() {
    let mut e = engine();
    assert_eq!(
        walks(&mut e, "t", "delete from t x where x.g = 6"),
        (1, String::from("86/213"))
    );
}
