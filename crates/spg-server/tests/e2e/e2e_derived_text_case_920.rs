//! 9.2.0 — a text column a derived table computes compares with case, as
//! every text value does on PostgreSQL. SPG gave such a column the
//! case-insensitive collation MySQL sessions use, so `WHERE n = 'X'` over
//! `(SELECT lower('X') AS n)` matched and a filter over VALUES returned
//! rows whose case differed. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_computed_text_column_compares_with_case() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    // a value of a type made here is typed only at run time
    ok(&mut s, "CREATE DOMAIN dtx AS text");
    for (sql, want) in [
        (
            "SELECT count(*) FROM (SELECT 'X'::dtx AS n) s WHERE n = 'x'",
            "0",
        ),
        (
            "SELECT count(*) FROM (SELECT DISTINCT n FROM \
             (SELECT 'a'::dtx AS n UNION ALL SELECT 'A'::dtx) u) s",
            "2",
        ),
        (
            "SELECT count(*) FROM (VALUES ('WALWrite'), ('WalWrite')) v(n) WHERE n = 'WALWrite'",
            "1",
        ),
        (
            "SELECT count(*) FROM (SELECT lower('X') AS n) s WHERE n = 'X'",
            "0",
        ),
        (
            "SELECT count(*) FROM (SELECT x || '' AS n FROM (VALUES ('Q')) v(x)) s WHERE n = 'q'",
            "0",
        ),
        (
            "SELECT count(*) FROM (SELECT DISTINCT n FROM (VALUES ('a'), ('A')) v(n)) s",
            "2",
        ),
        (
            "SELECT count(*) FROM (SELECT n FROM (VALUES ('a'), ('A')) v(n) GROUP BY n) s",
            "2",
        ),
        (
            "SELECT count(*) FROM (SELECT 'a' AS n UNION SELECT 'A') s",
            "2",
        ),
        (
            "SELECT count(*) FROM (SELECT 'b' AS n) s WHERE n IN ('B')",
            "0",
        ),
        (
            "SELECT count(*) FROM (VALUES ('k')) a(x) JOIN (VALUES ('K')) b(y) ON a.x = b.y",
            "0",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    let _ = child.kill();
}
