//! ALTER SUBSCRIPTION's changes are kept across a restart.

use crate::e2e_drop_column_920::{across_restarts, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

/// A subscription's ALTERs survive a restart: from the log and from a
/// checkpoint's image alike.
#[test]
fn a_subscriptions_alters_survive_a_restart() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "create subscription s9 connection 'host=up dbname=x' publication p1 with (connect = false)",
        "alter subscription s9 connection 'host=up2 dbname=y'",
        "alter subscription s9 set publication p2, p3 with (refresh = false)",
        "alter subscription s9 set (slot_name = none)",
        "alter subscription s9 rename to s9b",
    ] {
        ok(&mut s, sql);
    }
    drop(s);
    let child = across_restarts(&dir, child, |s| {
        assert_eq!(
            ok(
                s,
                "select subname || ' ' || subconninfo || ' ' || subpublications::text || ' ' || \
                 coalesce(subslotname::text, '-') from pg_subscription"
            ),
            vec!["s9b host=up2 dbname=y {p2,p3} -"]
        );
    });
    let _guard = crate::common::ChildGuard(child);
}
