//! Counting by primary-key probe counts only the rows the statement can
//! see. A deleted row keeps its key in the index until vacuum, and three
//! shortcuts read "the key is in the index" as "the row exists": a
//! correlated `count(*)` on the key, `count(*) … IN (list)` and
//! `count(*) … IN (subquery)`. Each counted rows deleted a statement
//! earlier, and rows a running transaction had deleted. PostgreSQL 18.6
//! gives the expected values below.

use spg_engine::{Engine, QueryResult};

fn ok(e: &mut Engine, sql: &str) {
    e.execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
}

fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    match e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"))
    {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| {
                r.values
                    .iter()
                    .map(spg_engine::eval::value_to_text)
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect(),
        other => panic!("{sql}: {other:?}"),
    }
}

const CORRELATED: &str =
    "SELECT c.id, (SELECT count(*) FROM p WHERE p.id = c.pid) FROM c ORDER BY 1";

fn fixture() -> Engine {
    let mut e = Engine::new();
    ok(&mut e, "CREATE TABLE p (id int PRIMARY KEY)");
    ok(&mut e, "CREATE TABLE c (id int, pid int)");
    ok(&mut e, "INSERT INTO p SELECT generate_series(1, 5)");
    ok(
        &mut e,
        "INSERT INTO c SELECT g, g FROM generate_series(1, 5) g",
    );
    ok(&mut e, "DELETE FROM p WHERE id = 3");
    e
}

#[test]
fn a_correlated_count_does_not_see_a_deleted_row() {
    let mut e = fixture();
    assert_eq!(
        rows(&mut e, CORRELATED),
        ["1|1", "2|1", "3|0", "4|1", "5|1"]
    );
    ok(&mut e, "BEGIN");
    ok(&mut e, "DELETE FROM p WHERE id = 4");
    assert_eq!(
        rows(&mut e, CORRELATED),
        ["1|1", "2|1", "3|0", "4|0", "5|1"]
    );
    ok(&mut e, "ROLLBACK");
    assert_eq!(
        rows(&mut e, CORRELATED),
        ["1|1", "2|1", "3|0", "4|1", "5|1"]
    );
}

#[test]
fn a_count_over_a_key_list_does_not_see_a_deleted_row() {
    let mut e = fixture();
    assert_eq!(
        rows(&mut e, "SELECT count(*) FROM p WHERE id IN (1, 2, 3)"),
        ["2"]
    );
    assert_eq!(
        rows(
            &mut e,
            "SELECT count(*) FROM p WHERE id IN (SELECT pid FROM c)"
        ),
        ["4"]
    );
    ok(&mut e, "BEGIN");
    ok(&mut e, "DELETE FROM p WHERE id = 5");
    assert_eq!(
        rows(&mut e, "SELECT count(*) FROM p WHERE id IN (4, 5)"),
        ["1"]
    );
    assert_eq!(
        rows(
            &mut e,
            "SELECT count(*) FROM p WHERE id IN (SELECT pid FROM c)"
        ),
        ["3"]
    );
    ok(&mut e, "ROLLBACK");
}

#[test]
fn a_key_the_list_names_twice_is_one_row() {
    let mut e = fixture();
    assert_eq!(
        rows(&mut e, "SELECT count(*) FROM p WHERE id IN (1, 1, 2)"),
        ["2"]
    );
    ok(&mut e, "INSERT INTO c VALUES (6, 1)");
    assert_eq!(
        rows(
            &mut e,
            "SELECT count(*) FROM p WHERE id IN (SELECT pid FROM c)"
        ),
        ["4"]
    );
}
