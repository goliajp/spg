//! 9.2.0 — what a REPEATABLE READ or SERIALIZABLE transaction writes
//! through a view, or through an ON DELETE / ON UPDATE CASCADE, is kept by
//! its COMMIT, as PG18 keeps it; a write skew through a view is refused.

use spg_engine::{Engine, QueryResult, TxId};

const IMPLICIT: TxId = TxId(0);

fn run(e: &mut Engine, sql: &str, tx: TxId) {
    e.execute_in(sql, tx)
        .unwrap_or_else(|err| panic!("{sql}: {err}"));
}

fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    match e
        .execute_in(sql, IMPLICIT)
        .unwrap_or_else(|err| panic!("{sql}: {err}"))
    {
        QueryResult::Rows { rows, .. } => (rows.iter())
            .map(|r| {
                let cells: Vec<String> = r
                    .values
                    .iter()
                    .map(spg_engine::eval::value_to_text)
                    .collect();
                cells.join("|")
            })
            .collect(),
        other => panic!("{sql}: {other:?}"),
    }
}

fn engine() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE pa (id int PRIMARY KEY)",
        "CREATE TABLE ch (id int, pid int REFERENCES pa ON DELETE CASCADE ON UPDATE CASCADE)",
        "CREATE TABLE ta (a int, b int)",
        "CREATE VIEW va AS SELECT a, b FROM ta",
        "INSERT INTO pa VALUES (1), (2), (3)",
        "INSERT INTO ch VALUES (10, 1), (20, 2), (30, 3)",
    ] {
        run(&mut e, sql, IMPLICIT);
    }
    e
}

fn committed(level: &str) {
    let mut e = engine();
    let t = TxId(21);
    run(&mut e, &format!("BEGIN ISOLATION LEVEL {level}"), t);
    for sql in [
        "INSERT INTO va VALUES (1, 2), (3, 4)",
        "UPDATE va SET b = 9 WHERE a = 3",
        "DELETE FROM va WHERE a = 1",
        "DELETE FROM pa WHERE id = 1",
        "UPDATE pa SET id = 5 WHERE id = 2",
        "COMMIT",
    ] {
        run(&mut e, sql, t);
    }
    assert_eq!(
        rows(&mut e, "SELECT * FROM ta ORDER BY a"),
        ["3|9"],
        "{level}"
    );
    assert_eq!(
        rows(&mut e, "SELECT * FROM ch ORDER BY id"),
        ["20|5", "30|3"],
        "{level}"
    );
}

#[test]
fn repeatable_read_keeps_view_and_cascade_writes() {
    committed("REPEATABLE READ");
}

#[test]
fn serializable_keeps_view_and_cascade_writes() {
    committed("SERIALIZABLE");
}

#[test]
fn rollback_takes_back_view_and_cascade_writes() {
    let mut e = engine();
    let t = TxId(22);
    run(&mut e, "BEGIN ISOLATION LEVEL REPEATABLE READ", t);
    run(&mut e, "INSERT INTO va VALUES (7, 7)", t);
    run(&mut e, "DELETE FROM pa WHERE id = 1", t);
    run(&mut e, "ROLLBACK", t);
    assert_eq!(rows(&mut e, "SELECT * FROM ta"), Vec::<String>::new());
    assert_eq!(rows(&mut e, "SELECT count(*) FROM ch"), ["3"]);
}

/// Each reads the table the other writes, one of them through a view.
#[test]
fn write_skew_through_a_view_is_refused() {
    let mut e = engine();
    run(&mut e, "CREATE TABLE tb (a int)", IMPLICIT);
    let (t1, t2) = (TxId(31), TxId(32));
    for t in [t1, t2] {
        run(&mut e, "BEGIN ISOLATION LEVEL SERIALIZABLE", t);
    }
    run(&mut e, "SELECT count(*) FROM tb", t1);
    run(&mut e, "SELECT count(*) FROM ta", t2);
    run(&mut e, "INSERT INTO va VALUES (1, 1)", t1);
    run(&mut e, "INSERT INTO tb VALUES (1)", t2);
    run(&mut e, "COMMIT", t1);
    let second = e.execute_in("COMMIT", t2);
    assert!(
        second
            .as_ref()
            .is_err_and(|err| err.to_string().contains("could not serialize")),
        "{second:?}"
    );
    assert_eq!(rows(&mut e, "SELECT * FROM ta"), ["1|1"]);
    assert_eq!(rows(&mut e, "SELECT * FROM tb"), Vec::<String>::new());
}
