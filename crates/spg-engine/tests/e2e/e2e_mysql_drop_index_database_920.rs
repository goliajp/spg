//! 9.2.0 — `ALTER TABLE t DROP INDEX i` and `DROP INDEX i ON t` find `t`
//! as every other statement does: in the session's database, under any
//! spelling MySQL's `lower_case_table_names = 1` allows. The table was
//! matched by its stored key, so in a database CREATE DATABASE made the
//! drop answered that the table does not exist, and a namesake in the
//! datadir's own database could lose its index instead.

use spg_engine::{Engine, QueryResult};

fn count(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap() {
        QueryResult::Rows { rows, .. } => spg_engine::eval::value_to_text(&rows[0].values[0]),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_dropped_index_is_the_one_of_this_database_s_table() {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "create table `P` (a int, key `Ka` (a))",
        "create database nc",
        "use nc",
        "create table `P` (a int, key `Ka` (a), key `Kb` (a))",
        "alter table P drop index Ka",
        "drop index Kb on p",
    ] {
        e.execute(sql)
            .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
    }
    assert!(e.execute("drop index Ka on p").is_err());
    let q = "select count(*) from information_schema.statistics where index_name in ('Ka', 'Kb')";
    assert_eq!(count(&mut e, q), "0");
    // the datadir's own `P` keeps its index
    e.execute("use app").unwrap();
    assert_eq!(count(&mut e, q), "1");
}
