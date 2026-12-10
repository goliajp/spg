//! 9.2.0 — a DROP VIEW that names another session's temporary view by
//! the key it is stored under takes that view and leaves the dropping
//! session's own temporary view of the same name. SPG took the name off
//! the dropping session's list as well: its own view could no longer be
//! read, was not dropped when the session ended, and the next session in
//! the same temporary namespace could not make a view of that name. On
//! PostgreSQL 18.6 `DROP VIEW pg_temp_N.v`, written by a superuser in
//! another session, takes only that session's `v`.

use crate::e2e_drop_column_920::{reconnect, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn dropping_another_sessions_temporary_view_keeps_ones_own() {
    let dir = unique_dir();
    let (child, mut a) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    let mut b = reconnect(&dir);
    ok(&mut a, "create temp view v as select 1 as a");
    ok(&mut b, "create temp view v as select 2 as a");
    assert_eq!(
        ok(&mut b, "select pg_my_temp_schema()::regnamespace"),
        vec!["pg_temp_2"]
    );
    ok(&mut b, "drop view \"__spg_temp_1__v\"");
    assert_eq!(ok(&mut b, "select a from v"), vec!["2"]);
    let (e, _) = err_detail(&mut a, "select a from v");
    assert_eq!(e, "42P01 relation \"v\" does not exist");
    // the session still holds its own view, to drop and make again
    ok(&mut b, "drop view v");
    let (e, _) = err_detail(&mut b, "select a from v");
    assert_eq!(e, "42P01 relation \"v\" does not exist");
    ok(&mut b, "create temp view v as select 3 as a");
    assert_eq!(ok(&mut b, "select a from v"), vec!["3"]);
}
