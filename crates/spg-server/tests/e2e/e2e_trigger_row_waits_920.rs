//! 9.2.0 — an UPDATE or DELETE that writes row by row (its target has
//! BEFORE row triggers) and has to wait for a row another transaction
//! holds runs again over every row it matched, not only the one it waited
//! for. Session A updates key 2 in an open transaction, session B updates
//! or deletes every row and waits, A commits: PostgreSQL 18.6 answers
//! `UPDATE 3` with `1|1 2|51 3|1`, and `DELETE 3` with an empty table. The
//! run after the wait used to take up key 2 alone.

use crate::e2e_epq_reinserted_key_920::{interleave, server};

#[test]
fn a_row_by_row_statement_that_waited_takes_up_every_row_again() {
    let setup = [
        "DROP TABLE IF EXISTS w5",
        "CREATE TABLE w5 (k int PRIMARY KEY, v int)",
        "INSERT INTO w5 VALUES (1, 0), (2, 0), (3, 0)",
        "CREATE OR REPLACE FUNCTION w5f() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
         IF tg_op = 'DELETE' THEN RETURN old; END IF; RETURN new; END $$",
        "CREATE TRIGGER b BEFORE UPDATE OR DELETE ON w5 FOR EACH ROW EXECUTE FUNCTION w5f()",
    ];
    let hold = ["UPDATE w5 SET v = 50 WHERE k = 2"];
    let look = "SELECT k, v FROM w5 ORDER BY k";
    let cases: [(&str, &str, &[&str]); 2] = [
        (
            "UPDATE w5 SET v = v + 1",
            "UPDATE 3",
            &["1|1", "2|51", "3|1"],
        ),
        ("DELETE FROM w5", "DELETE 3", &[]),
    ];
    let (_guard, addr) = server(true);
    for (b_stmt, want, after) in cases {
        let (r, rows) = interleave(&addr, &setup, &hold, b_stmt, false, look);
        assert_eq!(r, Ok((want.to_string(), vec![])), "{b_stmt}");
        assert_eq!(rows, after, "{b_stmt}");
    }
}
