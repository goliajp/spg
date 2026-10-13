//! 9.2.0 — a row or a record's text casts to a table's or view's row
//! type, field by field: `ROW(1, 'x')::tl` is `(1,x)` of type `tl`. SPG
//! refused every such cast but NULL's, with `cannot cast type record to
//! tl`. Expected values are PostgreSQL 18.6's.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::{err, start};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_row_casts_to_a_relations_row_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE tl (a int, b text)",
        "CREATE TABLE \"T\" (a int)",
        "CREATE VIEW vw AS SELECT 1 AS k",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT ROW(1, 'x')::tl, ROW(1)::\"T\", '(2,y)'::tl, (ROW(3, 'z')::tl).b, pg_typeof(ROW(1, 'x')::tl)",
            "(1,x)|(1)|(2,y)|z|tl\n",
        ),
        ("SELECT ROW(5)::vw, pg_typeof(ROW(5)::vw)", "(5)|vw\n"),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    for (sql, want) in [
        ("SELECT ROW(1)::tl", "cannot cast type record to tl"),
        (
            "SELECT ROW('q', 'x')::tl",
            "invalid input syntax for type integer: \"q\"",
        ),
        ("SELECT 1::tl", "cannot cast type integer to tl"),
    ] {
        assert!(err(&mut s, sql).contains(want), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
