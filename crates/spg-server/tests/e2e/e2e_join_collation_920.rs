//! 9.2.0 — an aggregate over a join compares by its column's collation.
//!
//! A join names its columns `t.x`, and `min`, `max` and an aggregate's
//! `ORDER BY` looked the column up as `x`, found nothing, and compared
//! under the database's collation: over `x text COLLATE "C"`,
//! `min(x)` answered `a` where PostgreSQL 18.6 answers `B`. On a locale
//! database, as the published image is; on a byte-order one the two
//! collations agree and nothing shows.

use crate::common;
use crate::e2e_drop_column_920::one;
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

#[test]
fn an_aggregate_over_a_join_keeps_the_columns_collation() {
    let dir = unique_dir();
    let (mut child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .env("SPG_LC_COLLATE", "en_US.utf8")
        .spawn();
    let mut s = connect(&addrs.pgwire.expect("pgwire"));
    for sql in [
        "CREATE TABLE u (x text COLLATE \"C\")",
        "INSERT INTO u VALUES ('b'), ('B'), ('a')",
        "CREATE TABLE one (k int)",
        "INSERT INTO one VALUES (1)",
        "CREATE TABLE v (x text)",
        "INSERT INTO v VALUES ('b'), ('B'), ('a')",
    ] {
        ok(&mut s, sql);
    }
    // the database's own order, which the column overrides
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(x COLLATE \"default\", ',' ORDER BY x COLLATE \"default\") FROM u"
        ),
        "a,b,B"
    );
    for (sql, want) in [
        ("SELECT min(x), max(x) FROM u, one", "B|b"),
        ("SELECT string_agg(x, ',' ORDER BY x) FROM u, one", "B,a,b"),
        (
            "SELECT string_agg(x, ',' ORDER BY x) FROM u JOIN one ON true",
            "B,a,b",
        ),
        (
            "SELECT string_agg(u.x, ',' ORDER BY u.x) FROM u, one GROUP BY k",
            "B,a,b",
        ),
        ("SELECT min(x || '') FROM u, one", "B"),
        // the same name in two tables: each by its own
        (
            "SELECT min(u.x), min(v.x), string_agg(v.x, ',' ORDER BY v.x) FROM u, v WHERE u.x = v.x",
            "B|a|a,b,B",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
