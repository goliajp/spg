//! 9.2.0 — a MERGE with RETURNING describes its columns, so it runs over
//! the extended protocol. Describe answered NoData and Execute then sent
//! rows, which every client refuses (psql: `server sent data ("D"
//! message) without prior row description`). Expected values are
//! PostgreSQL 18.6's.

use crate::common;
use crate::e2e_from_item_describe_wire_v7410::{describe_and_run, server};

#[test]
fn a_merge_with_returning_describes_its_columns() {
    let (raw, mut s) = server();
    let _guard = common::ChildGuard(raw);
    for sql in [
        "CREATE TABLE t (a int PRIMARY KEY, b text)",
        "CREATE TABLE src (k int, w text)",
        "INSERT INTO t VALUES (1, 'x'), (2, 'y')",
        "INSERT INTO src VALUES (1, 'p'), (5, 'q')",
    ] {
        describe_and_run(&mut s, sql, &[]);
    }
    let got = describe_and_run(
        &mut s,
        "MERGE INTO t USING src s ON t.a = s.k WHEN MATCHED THEN UPDATE SET b = s.w \
         WHEN NOT MATCHED THEN INSERT VALUES (s.k, s.w) RETURNING merge_action(), t.a, s.w",
        &[],
    );
    assert_eq!(got.columns, ["merge_action", "a", "w"]);
    assert_eq!(got.rows, ["UPDATE", "INSERT"]);
    let got = describe_and_run(
        &mut s,
        "MERGE INTO t USING (VALUES ($1::int)) s(k) ON t.a = s.k WHEN MATCHED THEN DELETE \
         RETURNING merge_action(), a, b, s.k",
        &["5"],
    );
    assert_eq!(got.columns, ["merge_action", "a", "b", "k"]);
    assert_eq!(got.rows, ["DELETE"]);
}
