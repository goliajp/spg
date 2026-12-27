//! 9.2.0 — a block that `AND CHAIN` opened works in a copy of the database,
//! and the host's switch to writing in place comes with the next `BEGIN`.

use spg_engine::{Engine, QueryResult, TxId};

fn run(e: &mut Engine, tx: TxId, sql: &str) {
    (e.enter_write().execute_in(sql, tx)).unwrap_or_else(|x| panic!("{sql}: {x:?}"));
}

fn cell(e: &mut Engine, sql: &str) -> String {
    match e.enter_read().execute_readonly(sql) {
        Ok(QueryResult::Rows { rows, .. }) => spg_engine::eval::value_to_text(&rows[0].values[0]),
        other => panic!("{sql}: {other:?}"),
    }
}

/// The block keeps the copy it has written or marked with a savepoint.
#[test]
fn a_block_that_used_its_copy_keeps_it() {
    for (did, kept) in [
        ("INSERT INTO p VALUES (3)", "1,2,3,4"),
        ("CREATE TABLE q (i int)", "1,2,4"),
        ("SAVEPOINT s", "1,2,4"),
    ] {
        let mut root = Engine::new();
        root.detach_world();
        let (mut a, mut b) = (root.connect(), root.connect());
        for sql in [
            "CREATE TABLE p (id int PRIMARY KEY)",
            "CREATE TABLE c (id int PRIMARY KEY)",
            "INSERT INTO p VALUES (1), (2)",
        ] {
            a.enter_write().execute(sql).expect(sql);
        }
        let tx = a.alloc_tx_id();
        run(&mut a, tx, "BEGIN");
        a.begin_row_redo(tx);
        run(&mut a, tx, "COMMIT AND CHAIN");
        run(&mut a, tx, did);
        run(&mut a, tx, "BEGIN");
        a.begin_row_redo(tx);
        if did == "SAVEPOINT s" {
            run(&mut a, tx, "INSERT INTO p VALUES (3)");
            run(&mut a, tx, "ROLLBACK TO s");
        }
        run(&mut a, tx, "INSERT INTO p VALUES (4)");
        run(&mut a, tx, "COMMIT");
        let ids = "SELECT string_agg(id::text, ',' ORDER BY id) FROM p";
        assert_eq!(cell(&mut b, ids), kept, "{did}");
        assert_eq!(cell(&mut b, "SELECT count(*) FROM c"), "0", "{did}");
    }
}
