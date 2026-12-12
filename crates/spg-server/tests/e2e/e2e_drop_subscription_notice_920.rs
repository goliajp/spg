//! 9.2.0 — `DROP SUBSCRIPTION IF EXISTS` of a subscription that does not
//! exist says it skips, as PostgreSQL 18.6 does, before it completes.

use crate::common::ChildGuard;
use crate::e2e_drop_column_920::start;
use crate::e2e_drop_if_exists_notices_920::answered;
use crate::e2e_error_position_900::query;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn drop_subscription_if_exists_says_it_skips() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = ChildGuard(child);
    assert_eq!(
        answered(&query(&mut s, "DROP SUBSCRIPTION IF EXISTS nosuch")),
        [
            "NOTICE 00000 subscription \"nosuch\" does not exist, skipping",
            "COMPLETE DROP SUBSCRIPTION",
        ]
    );
}
