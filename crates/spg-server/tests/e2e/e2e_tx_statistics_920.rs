//! 9.2.0 — the statistics a transaction block gathers: no other session
//! sees them before the COMMIT, they outlive a crash after it, and the
//! time of the ANALYZE is reported whether it committed or not.

use crate::e2e_drop_column_920::{across_restarts, one, reconnect, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn other_sessions_see_them_at_the_commit() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE sa (a int)");
    ok(
        &mut s,
        "INSERT INTO sa SELECT g % 5 FROM generate_series(1, 20) g",
    );
    let stats = "SELECT n_distinct FROM pg_stats WHERE tablename = 'sa'";
    let when = "SELECT last_analyze IS NOT NULL FROM pg_stat_user_tables WHERE relname = 'sa'";
    let mut other = reconnect(&dir);
    for (end, kept) in [("ROLLBACK", ""), ("COMMIT", "-0.25")] {
        ok(&mut s, "BEGIN");
        // a row written before and one after
        ok(&mut s, "UPDATE sa SET a = a");
        ok(&mut s, "ANALYZE sa");
        ok(&mut s, "UPDATE sa SET a = a");
        assert_eq!(one(&mut s, stats), "-0.25");
        assert_eq!(one(&mut other, stats), "");
        assert_eq!(one(&mut other, when), "t");
        ok(&mut s, end);
        assert_eq!(one(&mut s, stats), kept, "{end}");
        assert_eq!(one(&mut other, stats), kept, "{end}");
    }
    let child = across_restarts(&dir, child, |s| assert_eq!(one(s, stats), "-0.25"));
    let _guard = crate::common::ChildGuard(child);
}
