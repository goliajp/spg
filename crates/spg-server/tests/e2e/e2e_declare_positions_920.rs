//! 9.2.0 — an error in the query of DECLARE CURSOR is pointed at, as one in
//! the same query alone is; it had no position. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_error_in_a_cursor_s_query_is_pointed_at() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "CREATE TABLE dt (a int)");
    for (sql, at) in [
        ("DECLARE c CURSOR FOR SELECT nosuchfn(1)", "nosuchfn"),
        (
            "DECLARE c CURSOR FOR SELECT nextval('nosuchseq')",
            "'nosuchseq'",
        ),
        ("DECLARE c CURSOR FOR SELECT nosuch FROM dt", "nosuch"),
        ("DECLARE c CURSOR FOR SELECT * FROM nosuchtbl", "nosuchtbl"),
        (
            "DECLARE c SCROLL CURSOR WITH HOLD FOR SELECT a::nosuchtype FROM dt",
            "nosuchtype",
        ),
        (
            "DECLARE c CURSOR FOR WITH w AS (SELECT nosuch FROM dt) SELECT * FROM w",
            "nosuch",
        ),
    ] {
        ok(&mut s, "BEGIN");
        let (_, _, position) = refused(&mut s, sql);
        let want = (sql[..sql.find(at).unwrap()].chars().count() + 1).to_string();
        assert_eq!(position, Some(want), "{sql}");
        ok(&mut s, "ROLLBACK");
    }
}
