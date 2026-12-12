//! 9.2.0 — a COLLATE naming no collation is refused with PostgreSQL's
//! 42704 and its words, at the COLLATE clause; SPG answered 42000 `is not
//! one this build can perform`. Expected answers are PostgreSQL 18.6's.

use crate::common::ChildGuard;
use crate::e2e_error_position_900::{at, open, refused, run};
use crate::e2e_table_locks_920::{spawn, unique_dir};

#[test]
fn an_unknown_collation_in_order_by_is_42704() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _child = ChildGuard(child);
    let mut s = open(&addr);
    run(&mut s, "CREATE TABLE g8_col (x text)");
    let sql = "SELECT x FROM g8_col ORDER BY x COLLATE \"nosuch\"";
    assert_eq!(
        refused(&mut s, sql),
        (
            String::from("42704"),
            String::from("collation \"nosuch\" for encoding \"UTF8\" does not exist"),
            Some(at(sql, "COLLATE")),
        )
    );
}
