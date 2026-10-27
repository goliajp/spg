//! 9.2.0 — a numeric column holding a value past 38 digits is sorted and
//! checkpointed. The row encoding a sort spills through, and a checkpoint
//! writes, had no form for one: `ORDER BY` or `CHECKPOINT` on such a table
//! stopped the whole server (9.0.4 and 9.1.0 alike), and it stopped again
//! on the same query after a restart.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_numeric_past_38_digits_is_sorted_checkpointed_and_read_back() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let e39 = format!("1{}", "0".repeat(39));
    let want = [
        String::from("-Infinity"),
        String::from("2"),
        e39.clone(),
        format!("{e39}.5"),
        String::from("NaN"),
    ];
    ok(&mut s, "create table bk (x numeric)");
    ok(
        &mut s,
        &format!("insert into bk values ({e39}), ('NaN'), (2), ('-Infinity'), ({e39}.5)"),
    );
    assert_eq!(ok(&mut s, "select x from bk order by x"), want);
    ok(&mut s, "checkpoint");
    ok(&mut s, "insert into bk values (-1e39)");
    child.kill().unwrap();
    child.wait().unwrap();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    let mut after = want.to_vec();
    after.insert(1, format!("-{e39}"));
    assert_eq!(ok(&mut s, "select x from bk order by x"), after);
}
