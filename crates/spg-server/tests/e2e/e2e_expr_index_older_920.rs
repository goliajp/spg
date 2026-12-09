//! 9.2.0 — an expression index over rows an older release's log inserts.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::unique_dir;
use std::net::TcpStream;

/// An index on `extract(julian from ts)` over rows a 9.1.0 log inserts finds them by the value
/// this release computes, which differs from 9.1.0's past the twentieth place. The fixture is
/// the log 9.1.0 left when killed after:
///
/// ```text
///   CREATE TABLE j (k int, ts timestamp)
///   CREATE INDEX j_jd ON j ((extract(julian from ts)))
///   INSERT INTO j VALUES (1, '2024-01-01 00:00:00.000001'), (2, '2024-01-01 08:00'),
///       (3, '2024-01-01 12:00')
/// ```
#[test]
fn an_older_release_julian_index_finds_its_rows() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution/910-wal-julian-index");
    let dir = unique_dir();
    crate::e2e_comments_920::copy_dir(&fixture, &dir);
    let (child, mut s) = start(&dir);
    let mut child = crate::common::ChildGuard(child);
    let find = |s: &mut TcpStream| {
        [
            "2460311.0000000000115740740740740741",
            "2460311.33333333333333333333",
            "2460311.5",
        ]
        .map(|v| {
            one(
                s,
                &format!("SELECT k FROM j WHERE extract(julian from ts) = {v}"),
            )
        })
        .join(",")
    };
    let plan = one(
        &mut s,
        "EXPLAIN SELECT k FROM j WHERE extract(julian from ts) = 2460311.5",
    );
    assert!(
        plan.contains("j_jd"),
        "the lookup does not use the index: {plan}"
    );
    assert_eq!(find(&mut s), "1,2,3");
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    assert_eq!(find(&mut s), "1,2,3");
}
