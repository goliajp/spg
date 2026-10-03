//! 9.2.0 — arrays compare element by element wherever values are ordered,
//! as on PostgreSQL.
//!
//! Only a statement's own ORDER BY sorted arrays that way. An aggregate's
//! ORDER BY, `min` / `max` and a window's ORDER BY compared their printed
//! forms, so `max` of `{5,6}`, `{9}`, `{10}` answered `{9}`. Expected values
//! are PostgreSQL 18.6's for the same statements.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::ok;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn arrays_order_by_their_elements() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE zi (id int, p int[], t text[])",
        "INSERT INTO zi VALUES (1, '{5,6}', '{b}'), (2, '{10}', '{a,b}'), (3, '{9}', '{a}'), \
         (4, '{9,NULL}', NULL)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT array_agg(id ORDER BY p), array_agg(id ORDER BY p DESC), \
             array_agg(id ORDER BY t) FROM zi",
            "{1,3,4,2}|{2,4,3,1}|{3,2,1,4}",
        ),
        (
            "SELECT min(p), max(p), min(t), max(t) FROM zi",
            "{5,6}|{10}|{a}|{b}",
        ),
        (
            "SELECT string_agg(id || ':' || r, ' ' ORDER BY id) \
             FROM (SELECT id, row_number() OVER (ORDER BY p) AS r FROM zi) s",
            "1:1 2:4 3:2 4:3",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
