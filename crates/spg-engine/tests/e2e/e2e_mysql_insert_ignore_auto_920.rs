//! 9.2.0 — a MySQL row that `INSERT IGNORE` skips, or that `ON DUPLICATE
//! KEY UPDATE` turns into an update, takes no AUTO_INCREMENT value: the
//! rows inserted number on without a gap, `LAST_INSERT_ID()` moves only
//! for a value a kept row generated, and the counter still moves past
//! every row of the statement. SHOW CREATE TABLE and
//! `information_schema.tables.auto_increment` report that counter. The
//! answers are MySQL 9.7's (with `information_schema_stats_expiry = 0`,
//! as SPG reads statistics live). SPG numbered every row, kept or not,
//! and reported the counter from the rows that remain.

use spg_engine::{Engine, QueryResult};

fn my() -> Engine {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    e
}

fn rows(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap() {
        QueryResult::Rows { rows, .. } => (rows.iter())
            .map(|r| {
                (r.values.iter())
                    .map(spg_engine::eval::value_to_text)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect::<Vec<_>>()
            .join(", "),
        other => panic!("{other:?}"),
    }
}

fn run(e: &mut Engine, sql: &str) {
    e.execute(sql).unwrap();
}

#[test]
fn a_skipped_row_takes_no_value() {
    let mut e = my();
    run(
        &mut e,
        "create table a1 (id int auto_increment primary key, u int unique)",
    );
    run(&mut e, "insert into a1 (u) values (1)");
    run(&mut e, "insert ignore into a1 (u) values (1),(2),(3)");
    assert_eq!(
        rows(&mut e, "select id, u from a1 order by id"),
        "1 1, 2 2, 3 3"
    );
    run(&mut e, "insert ignore into a1 (u) values (9)");
    assert_eq!(rows(&mut e, "select id from a1 where u = 9"), "5");
}

#[test]
fn a_skipped_written_value_does_not_move_the_counter() {
    let mut e = my();
    run(
        &mut e,
        "create table a2 (id int auto_increment primary key, u int unique)",
    );
    run(
        &mut e,
        "insert ignore into a2 (id, u) values (null, 1), (10, 1), (null, 2), (null, 1), (null, 3)",
    );
    assert_eq!(
        rows(&mut e, "select id, u from a2 order by id"),
        "1 1, 2 2, 3 3"
    );
    assert_eq!(rows(&mut e, "select last_insert_id()"), "1");
    run(&mut e, "insert into a2 (u) values (7)");
    assert_eq!(rows(&mut e, "select id from a2 where u = 7"), "6");
}

#[test]
fn last_insert_id_stays_when_every_row_is_skipped() {
    let mut e = my();
    run(
        &mut e,
        "create table b2 (id int auto_increment primary key, u int unique)",
    );
    run(&mut e, "insert into b2 (u) values (1)");
    run(&mut e, "insert ignore into b2 (u) values (1)");
    assert_eq!(rows(&mut e, "select last_insert_id()"), "1");
    run(&mut e, "insert ignore into b2 (u) values (1),(2)");
    assert_eq!(rows(&mut e, "select last_insert_id()"), "3");
    run(
        &mut e,
        "insert into b2 (u) values (1),(5) on duplicate key update u = u + 100",
    );
    assert_eq!(
        rows(&mut e, "select id, u from b2 order by id"),
        "1 101, 3 2, 5 5"
    );
    assert_eq!(rows(&mut e, "select last_insert_id()"), "5");
    run(&mut e, "insert into b2 (u) values (6)");
    assert_eq!(rows(&mut e, "select id from b2 where u = 6"), "7");
}

#[test]
fn last_insert_id_skips_a_written_value() {
    let mut e = my();
    run(
        &mut e,
        "create table f1 (id int auto_increment primary key, u int unique)",
    );
    run(&mut e, "insert into f1 (u) values (1)");
    run(
        &mut e,
        "insert ignore into f1 (id, u) values (null, 1), (50, 2), (null, 3)",
    );
    assert_eq!(rows(&mut e, "select last_insert_id()"), "51");
    assert_eq!(
        rows(&mut e, "select id, u from f1 order by id"),
        "1 1, 50 2, 51 3"
    );
}

#[test]
fn a_select_source_numbers_its_kept_rows_too() {
    let mut e = my();
    run(
        &mut e,
        "create table a4 (id int auto_increment primary key, u int unique)",
    );
    run(
        &mut e,
        "insert ignore into a4 (u) select 1 union all select 1 union all select 2",
    );
    assert_eq!(rows(&mut e, "select id, u from a4 order by id"), "1 1, 2 2");
}

#[test]
fn the_reported_counter_is_past_every_reserved_value() {
    let mut e = my();
    run(
        &mut e,
        "create table e1 (id int auto_increment primary key, u int unique)",
    );
    run(&mut e, "create table e2 (a int)");
    let shown = "select table_name, auto_increment from information_schema.tables \
                 where table_name in ('e1', 'e2') order by 1";
    assert_eq!(rows(&mut e, shown), "e1 NULL, e2 NULL");
    run(&mut e, "insert into e1 (u) values (1)");
    run(&mut e, "insert ignore into e1 (u) values (1),(1)");
    assert_eq!(rows(&mut e, shown), "e1 4, e2 NULL");
    let ddl = rows(&mut e, "show create table e1");
    assert!(ddl.contains(" AUTO_INCREMENT=4 "), "{ddl}");
    run(&mut e, "delete from e1");
    assert_eq!(rows(&mut e, shown), "e1 4, e2 NULL");
    assert_eq!(
        rows(&mut e, "select @@information_schema_stats_expiry"),
        "0"
    );
    run(&mut e, "set information_schema_stats_expiry = 0");
}
