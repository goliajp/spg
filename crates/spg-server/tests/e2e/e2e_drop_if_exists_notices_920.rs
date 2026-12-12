//! 9.2.0 — a DROP … IF EXISTS that finds nothing says so in PostgreSQL's
//! NOTICE before it completes. Expected answers are PostgreSQL 18.6's.

use crate::common::ChildGuard;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{PgMessage, field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

/// Each notice, error and completion a statement answered, in order.
pub(crate) fn answered(messages: &[PgMessage]) -> Vec<String> {
    let f = |m: &PgMessage, code| field(&m.body, code).unwrap_or_default();
    messages
        .iter()
        .filter_map(|m| match m.ty {
            b'N' | b'E' => Some(format!("{} {} {}", f(m, b'S'), f(m, b'C'), f(m, b'M'))),
            b'C' => Some(format!(
                "COMPLETE {}",
                String::from_utf8_lossy(&m.body).trim_end_matches('\0')
            )),
            _ => None,
        })
        .collect()
}

#[test]
fn drop_constraint_if_exists_says_it_skips() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = ChildGuard(child);
    ok(&mut s, "CREATE TABLE s7 (a int)");
    assert_eq!(
        answered(&query(
            &mut s,
            "ALTER TABLE s7 DROP CONSTRAINT IF EXISTS nope_key"
        )),
        [
            "NOTICE 00000 constraint \"nope_key\" of relation \"s7\" does not exist, skipping",
            "COMPLETE ALTER TABLE",
        ]
    );
}
