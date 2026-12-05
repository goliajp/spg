//! 9.2.0 — a `COLLATE` on a sort key makes it another expression than the
//! select-list column it is written over. Under SELECT DISTINCT PostgreSQL
//! 18.6 refuses `SELECT DISTINCT s FROM k ORDER BY s COLLATE "C"` (42P10);
//! SPG sorted the de-duplicated rows and answered. A select-list entry with
//! the same `COLLATE`, a position and an output name stay accepted, and an
//! output name now also reaches through a `COLLATE` in the select list.
//! Expected values are PostgreSQL 18.6's.

use crate::common;
use crate::e2e_copy_903::{ok, rows, run};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

const NOT_LISTED: &str =
    "42P10: for SELECT DISTINCT, ORDER BY expressions must appear in select list";
const NOT_INITIAL: &str =
    "42P10: SELECT DISTINCT ON expressions must match initial ORDER BY expressions";

#[test]
fn distinct_order_by_collate_matches_postgres() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = common::ChildGuard(child);
    ok(
        &mut s,
        "CREATE TABLE k(s text COLLATE \"en-US-x-icu\", t text, n int)",
    );
    ok(
        &mut s,
        "INSERT INTO k VALUES ('b','x',1),('a','y',2),('B','x',3)",
    );
    for (sql, want) in [
        (
            r#"SELECT DISTINCT s FROM k ORDER BY s COLLATE "en-US-x-icu""#,
            NOT_LISTED,
        ),
        (
            r#"SELECT DISTINCT s FROM k ORDER BY s COLLATE "C""#,
            NOT_LISTED,
        ),
        (
            r#"SELECT DISTINCT s FROM k ORDER BY s COLLATE "default""#,
            NOT_LISTED,
        ),
        (
            r#"SELECT DISTINCT s FROM k ORDER BY s COLLATE "C" DESC"#,
            NOT_LISTED,
        ),
        (
            r#"SELECT DISTINCT s FROM k ORDER BY (s) COLLATE "C""#,
            NOT_LISTED,
        ),
        (
            r#"SELECT DISTINCT k.s FROM k ORDER BY s COLLATE "C""#,
            NOT_LISTED,
        ),
        (
            r#"SELECT DISTINCT s FROM k ORDER BY k.s COLLATE "C""#,
            NOT_LISTED,
        ),
        (
            r#"SELECT DISTINCT * FROM k ORDER BY s COLLATE "C""#,
            NOT_LISTED,
        ),
        (
            r#"SELECT DISTINCT s, t FROM k ORDER BY t COLLATE "C", s"#,
            NOT_LISTED,
        ),
        (
            r#"SELECT DISTINCT lower(s) FROM k ORDER BY lower(s) COLLATE "C""#,
            NOT_LISTED,
        ),
        (
            r#"SELECT DISTINCT lower(s) FROM k ORDER BY lower(s COLLATE "C")"#,
            NOT_LISTED,
        ),
        (
            r#"SELECT DISTINCT s || t FROM k ORDER BY s || t COLLATE "C""#,
            NOT_LISTED,
        ),
        (
            r#"SELECT DISTINCT s COLLATE "C" FROM k ORDER BY s COLLATE "POSIX""#,
            NOT_LISTED,
        ),
        (
            r#"SELECT DISTINCT s COLLATE "C" FROM k ORDER BY s COLLATE "en-US-x-icu""#,
            NOT_LISTED,
        ),
        (
            r#"SELECT DISTINCT ON (s) s, t FROM k ORDER BY s COLLATE "C", t"#,
            NOT_INITIAL,
        ),
    ] {
        let got = run(&mut s, sql, "").error;
        assert_eq!(got.as_deref(), Some(want), "{sql}");
    }
    for (sql, want) in [
        (r#"SELECT DISTINCT s FROM k ORDER BY s"#, "a\nb\nB"),
        (r#"SELECT DISTINCT s AS x FROM k ORDER BY x"#, "a\nb\nB"),
        (r#"SELECT DISTINCT s FROM k ORDER BY 1"#, "a\nb\nB"),
        (
            r#"SELECT DISTINCT s COLLATE "C" FROM k ORDER BY s COLLATE "C""#,
            "B\na\nb",
        ),
        (
            r#"SELECT DISTINCT s COLLATE "C" FROM k ORDER BY s"#,
            "B\na\nb",
        ),
        (
            r#"SELECT DISTINCT s COLLATE "C" AS x FROM k ORDER BY x"#,
            "B\na\nb",
        ),
        (
            r#"SELECT DISTINCT s COLLATE "C" FROM k ORDER BY 1"#,
            "B\na\nb",
        ),
        (
            r#"SELECT DISTINCT lower(s COLLATE "C") FROM k ORDER BY lower(s COLLATE "C")"#,
            "a\nb",
        ),
        (
            r#"SELECT DISTINCT ON (s) s, t FROM k ORDER BY s, t COLLATE "C""#,
            "a|y\nb|x\nB|x",
        ),
        (
            r#"SELECT s FROM k GROUP BY s ORDER BY s COLLATE "C""#,
            "B\na\nb",
        ),
    ] {
        assert_eq!(rows(&mut s, sql).trim_end_matches('\n'), want, "{sql}");
    }
}
