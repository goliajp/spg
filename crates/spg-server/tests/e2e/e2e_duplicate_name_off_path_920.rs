//! 9.2.0 — a FROM name the search path does not reach is named as the
//! statement wrote it at that item, also when the query text holds more
//! than one statement or the name is inside a routine body, and another
//! item writes it with a schema. Expected answers are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_missing_name_is_named_as_written_at_its_item() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t2 (a int)",
        "CREATE SCHEMA nowhere",
        "SET search_path = nowhere",
    ] {
        ok(&mut s, sql);
    }
    let missing = "42P01 relation \"t2\" does not exist";
    for sql in [
        "select 1 from public.t2, t2",
        "select 1; select 1 from public.t2, t2",
        "select 1 from public.t2; select 1 from t2, t2",
        "select 1 from t2, t2; select 1 from public.t2",
        "select 1 from public.t2 where false; select 1 from public.t2, t2",
        "do $$ begin perform 1 from public.t2, t2; end $$",
    ] {
        assert_eq!(err(&mut s, sql), missing, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
