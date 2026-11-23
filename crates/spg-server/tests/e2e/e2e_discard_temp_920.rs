//! 9.2.0 — DISCARD TEMP dropped nothing. It now drops the session's
//! temporary objects inside the statement's transaction, so a ROLLBACK
//! brings them back, as on PostgreSQL 18.6.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn discard_temp_in_a_block_rolls_back() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TEMP TABLE dtt (x int)");
    ok(&mut s, "INSERT INTO dtt VALUES (1)");
    ok(&mut s, "CREATE TEMP VIEW dtv AS SELECT * FROM dtt");
    ok(&mut s, "BEGIN");
    ok(&mut s, "DISCARD TEMP");
    let count = "SELECT count(*) FROM pg_class WHERE relnamespace = pg_my_temp_schema()";
    assert_eq!(one(&mut s, count), "0");
    ok(&mut s, "ROLLBACK");
    assert_eq!(one(&mut s, count), "2");
    assert_eq!(one(&mut s, "SELECT * FROM dtv"), "1");
    ok(&mut s, "BEGIN");
    ok(&mut s, "DISCARD TEMP");
    ok(&mut s, "COMMIT");
    assert_eq!(one(&mut s, count), "0");
    child.kill().unwrap();
    child.wait().unwrap();
}
