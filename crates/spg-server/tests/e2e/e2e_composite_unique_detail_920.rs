//! 9.2.0 — a unique violation on a composite column shows the key in the
//! type's own text form, `(1,a)`; SPG once wrote it as JSON,
//! `{"x":1,"y":"a"}`. Expected answers are PostgreSQL 18.6's.

use crate::common::ChildGuard;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn a_composite_key_shows_in_its_text_form() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = ChildGuard(child);
    ok(&mut s, "CREATE TYPE c AS (x int, y text)");
    ok(&mut s, "CREATE TABLE u (r c UNIQUE)");
    ok(&mut s, "INSERT INTO u VALUES (row(1, 'a'))");
    assert_eq!(
        err_detail(&mut s, "INSERT INTO u VALUES (row(1, 'a'))"),
        (
            String::from("23505 duplicate key value violates unique constraint \"u_r_key\""),
            String::from("Key (r)=((1,a)) already exists."),
        )
    );
}
