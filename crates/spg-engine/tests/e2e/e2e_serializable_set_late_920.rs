//! 9.2.0 — SERIALIZABLE set after BEGIN, when others committed in between:
//! the transaction reads what they wrote, as PostgreSQL 18.6's does, whose
//! snapshot its first query takes. A WITH query's name does not stand for a
//! table written with its schema, and a child row committed after a frozen
//! snapshot is not a foreign key's action to change.

use spg_engine::{Engine, EngineError, QueryResult, TxId};

const AUTO: TxId = TxId(0);
const A: TxId = TxId(41);
const B: TxId = TxId(42);

fn run(e: &mut Engine, sql: &str, tx: TxId) -> Vec<String> {
    let done = e
        .execute_in(sql, tx)
        .unwrap_or_else(|err| panic!("{sql}: {err}"));
    let QueryResult::Rows { rows, .. } = done else {
        return Vec::new();
    };
    (rows.iter())
        .map(|r| spg_engine::eval::value_to_text(&r.values[0]))
        .collect()
}

#[test]
fn the_snapshot_holds_what_committed_before_the_level_was_set() {
    let mut e = Engine::new();
    run(&mut e, "CREATE TABLE wb (i int)", AUTO);
    run(&mut e, "BEGIN", A);
    run(&mut e, "BEGIN ISOLATION LEVEL SERIALIZABLE", B);
    run(&mut e, "INSERT INTO wb VALUES (1)", B);
    run(&mut e, "COMMIT", B);
    let level = "SET TRANSACTION ISOLATION LEVEL SERIALIZABLE";
    run(&mut e, level, A);
    run(&mut e, "INSERT INTO wb VALUES (2)", AUTO);
    // set again, it takes a later one
    run(&mut e, level, A);
    run(&mut e, "INSERT INTO wb VALUES (3)", AUTO);
    assert_eq!(run(&mut e, "SELECT i FROM wb", A), ["1", "2"]);
    run(&mut e, "INSERT INTO wb VALUES (4)", A);
    run(&mut e, "COMMIT", A);
}

#[test]
fn a_with_query_is_not_the_table_of_its_name() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE wb (i int)",
        "INSERT INTO wb VALUES (7)",
        "CREATE VIEW v AS WITH wb AS (SELECT 1 AS i) SELECT wb.i FROM public.wb",
    ] {
        run(&mut e, sql, AUTO);
    }
    assert_eq!(run(&mut e, "SELECT i FROM v", AUTO), ["7"]);
    let def = run(&mut e, "SELECT pg_get_viewdef('v')", AUTO).concat();
    assert!(def.contains("FROM public.wb"), "{def}");
    assert!(e.execute("DROP TABLE wb").is_err());
    run(&mut e, "ALTER TABLE wb RENAME TO wc", AUTO);
    assert_eq!(run(&mut e, "SELECT i FROM v", AUTO), ["7"]);
}

/// In the table the statement writes too, in a transaction in place.
#[test]
fn an_action_on_a_row_its_snapshot_hides_fails() {
    for write in [
        "DELETE FROM t WHERE id = 1",
        "UPDATE t SET id = 9 WHERE id = 1",
    ] {
        let mut root = Engine::new();
        root.detach_world();
        let mut e = root.enter_write();
        let key = "p int REFERENCES t ON DELETE CASCADE ON UPDATE CASCADE";
        run(
            &mut e,
            &format!("CREATE TABLE t (id int PRIMARY KEY, {key})"),
            AUTO,
        );
        run(&mut e, "INSERT INTO t VALUES (1, NULL), (2, 1)", AUTO);
        run(&mut e, "BEGIN ISOLATION LEVEL REPEATABLE READ", A);
        e.begin_row_redo(A);
        assert_eq!(run(&mut e, "SELECT count(*) FROM t", A), ["2"]);
        run(&mut e, "INSERT INTO t VALUES (3, 1)", AUTO);
        let got = e.execute_in(write, A);
        assert!(
            matches!(got, Err(EngineError::SerializationFailure(_))),
            "{write}: {got:?}"
        );
        run(&mut e, "ROLLBACK", A);
        assert_eq!(
            run(&mut e, "SELECT id FROM t ORDER BY 1", AUTO),
            ["1", "2", "3"]
        );
    }
}
