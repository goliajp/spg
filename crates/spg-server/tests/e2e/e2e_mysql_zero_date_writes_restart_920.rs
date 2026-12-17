//! 9.2.0 — the zero dates a loose `NO_ZERO_DATE` session stores through an
//! expression, an explicit `DEFAULT` and an omitted column come back the
//! same after a crash, from a log of rows and from one of statements.

use crate::e2e_mysql_nonstrict_update_null_920::{crash, rows, start};
use crate::e2e_mysqlwire_query::exec_ok;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_zero_date_written_through_an_expression_survives_a_crash() {
    for row_redo in ["1", "0"] {
        let dir = unique_dir();
        let (guard, mut s) = start(&dir, row_redo);
        for sql in [
            "SET sql_mode = ''",
            "CREATE TABLE z (id INT PRIMARY KEY, d DATE)",
            "INSERT INTO z VALUES (1, '0000-00-00')",
            "CREATE TABLE c (id INT PRIMARY KEY, d DATE DEFAULT '0000-00-00')",
            "SET sql_mode = 'NO_ZERO_DATE'",
            "INSERT INTO c VALUES (1, COALESCE((SELECT d FROM z WHERE id = 1)))",
            "INSERT INTO c (id) VALUES (2)",
            "INSERT INTO c VALUES (3, DEFAULT)",
            "INSERT INTO c VALUES (4, '2020-01-01') ON DUPLICATE KEY UPDATE d = DEFAULT",
            "INSERT INTO c VALUES (4, '2020-01-01') ON DUPLICATE KEY UPDATE d = DEFAULT",
        ] {
            exec_ok(&mut s, sql);
        }
        let all = "SELECT id, d FROM c ORDER BY id";
        let zero = "0000-00-00";
        let want: Vec<String> = (1..=4).map(|id| format!("{id}|{zero}")).collect();
        assert_eq!(rows(&mut s, all), want, "row redo {row_redo}");
        crash(guard);
        let (_guard, mut s) = start(&dir, row_redo);
        assert_eq!(rows(&mut s, all), want, "row redo {row_redo}, recovered");
    }
}
