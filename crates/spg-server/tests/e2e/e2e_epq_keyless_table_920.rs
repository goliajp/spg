//! 9.2.0 — on a table with no key, a READ COMMITTED statement that waited
//! takes up only the rows its snapshot matched.
//!
//! `g6_e2 (id int, v int)` holds (0, 0). Session A inserts (1, 1) and sets
//! row 0's v to 5 in an open transaction; session B runs
//! `UPDATE g6_e2 SET v = v + 100` and waits; A commits. PostgreSQL 18.6
//! answers `UPDATE 1` and ends `0:105 1:1`. SPG ran the statement again
//! as it was when the table had no key to tell the rows apart, answered
//! `UPDATE 2` and ended `0:105 1:101`. The same for DELETE and
//! SELECT … FOR UPDATE. Expected answers are PostgreSQL 18.6's.

use crate::e2e_epq_reinserted_key_920::{interleave, server};

#[test]
fn a_waiter_on_a_keyless_table_leaves_rows_its_snapshot_never_saw() {
    let setup = [
        "DROP TABLE IF EXISTS g6_e2",
        "CREATE TABLE g6_e2 (id int, v int)",
        "INSERT INTO g6_e2 VALUES (0, 0)",
    ];
    let a_writes = [
        "INSERT INTO g6_e2 VALUES (1, 1)",
        "UPDATE g6_e2 SET v = 5 WHERE id = 0",
    ];
    let cases = [
        (
            "UPDATE g6_e2 SET v = v + 100",
            false,
            "UPDATE 1",
            vec![],
            vec!["0|105", "1|1"],
        ),
        ("DELETE FROM g6_e2", false, "DELETE 1", vec![], vec!["1|1"]),
        (
            "SELECT id, v FROM g6_e2 ORDER BY id FOR UPDATE",
            true,
            "SELECT 1",
            vec!["0|5"],
            vec!["0|5", "1|1"],
        ),
    ];
    for logged in [true, false] {
        let (_guard, addr) = server(logged);
        for (b_stmt, in_block, tag, rows, after) in &cases {
            let look = "SELECT id, v FROM g6_e2 ORDER BY id, v";
            let (r, seen) = interleave(&addr, &setup, &a_writes, b_stmt, *in_block, look);
            let what = format!("logged={logged} B={b_stmt}");
            let (got_tag, got_rows) = r.unwrap_or_else(|e| panic!("{what}: {e}"));
            let got_rows: Vec<&str> = got_rows.iter().map(String::as_str).collect();
            assert_eq!((got_tag.as_str(), got_rows), (*tag, rows.clone()), "{what}");
            assert_eq!(seen, *after, "{what}");
        }
    }
}
