//! 9.2.0 — a view whose query casts to a type the role has no USAGE on is
//! refused, as on PostgreSQL 18.6, wherever the cast is (a column, a WHERE,
//! a subquery the result does not show); the same query runs on its own and
//! CREATE TABLE AS checks only the columns it makes. SPG made every such
//! view. Expected values are PostgreSQL 18.6's.

use crate::e2e_copy_903::rows;
use crate::e2e_drop_column_920::{err, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_view_casting_to_a_type_without_usage_is_refused() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "CREATE ROLE vu1",
        "GRANT CREATE ON SCHEMA public TO vu1",
        "CREATE TYPE ve1 AS ENUM ('a')",
        "CREATE TYPE ve2 AS ENUM ('b')",
        "CREATE DOMAIN vd1 AS int",
        "CREATE TYPE vc1 AS (x int)",
        "REVOKE USAGE ON TYPE ve1 FROM PUBLIC",
        "REVOKE USAGE ON TYPE ve2 FROM PUBLIC",
        "REVOKE USAGE ON DOMAIN vd1 FROM PUBLIC",
        "REVOKE USAGE ON TYPE vc1 FROM PUBLIC",
        "SET ROLE vu1",
    ] {
        ok(&mut s, sql);
    }
    for (sql, ty) in [
        ("CREATE VIEW v1 AS SELECT NULL::ve1 AS a", "ve1"),
        (
            "CREATE VIEW v2 AS SELECT 1 AS a, NULL::ve2 AS b, NULL::ve1 AS c",
            "ve2",
        ),
        ("CREATE VIEW v3 AS SELECT NULL::ve1[] AS a", "ve1"),
        ("CREATE VIEW v4 AS SELECT NULL::vd1 AS a", "vd1"),
        ("CREATE VIEW v5 AS SELECT NULL::vc1 AS a", "vc1"),
        (
            "CREATE VIEW v6 (p, q) AS SELECT NULL::ve2, NULL::ve1",
            "ve2",
        ),
        (
            "CREATE VIEW v7 AS SELECT count(*) FROM (SELECT NULL::ve1 AS x) s",
            "ve1",
        ),
        (
            "CREATE VIEW v8 AS SELECT 1 AS a WHERE NULL::ve1 IS NULL",
            "ve1",
        ),
        (
            "CREATE VIEW v9 AS SELECT CAST(NULL AS ve1) IS NULL AS a",
            "ve1",
        ),
        ("CREATE TEMP VIEW v10 AS SELECT NULL::ve1 AS a", "ve1"),
        ("CREATE OR REPLACE VIEW v11 AS SELECT NULL::ve1 AS a", "ve1"),
    ] {
        let e = err(&mut s, sql);
        let denied = format!("permission denied for type {ty}");
        assert!(e.contains("42501") && e.contains(&denied), "{sql}: {e}");
    }
    // the query itself runs, and CREATE TABLE AS checks only its columns
    assert_eq!(rows(&mut s, "SELECT 'a'::ve1"), "a\n");
    ok(
        &mut s,
        "CREATE TABLE u1 AS SELECT count(*) FROM (SELECT NULL::ve1 AS x) s",
    );
    ok(&mut s, "CREATE VIEW v12 AS SELECT 1 AS a");
    ok(&mut s, "RESET ROLE");
    assert_eq!(
        rows(
            &mut s,
            "SELECT string_agg(relname, ',' ORDER BY relname) FROM pg_class \
             WHERE relname ~ '^(v[0-9]+|u1)$'"
        ),
        "u1,v12\n"
    );
}

/// PostgreSQL 18.6 puts no position on the refusal, a cast in WHERE included.
#[test]
fn the_refusal_has_no_position() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "CREATE ROLE vu2",
        "GRANT CREATE ON SCHEMA public TO vu2",
        "CREATE TYPE ve3 AS ENUM ('a')",
        "REVOKE USAGE ON TYPE ve3 FROM PUBLIC",
        "SET ROLE vu2",
    ] {
        ok(&mut s, sql);
    }
    for sql in [
        "CREATE VIEW w1 AS SELECT 1 AS a WHERE NULL::ve3 IS NULL",
        "CREATE VIEW w2 AS SELECT NULL::ve3 AS a",
    ] {
        let (code, message, position) = crate::e2e_error_position_900::refused(&mut s, sql);
        assert_eq!(
            (code.as_str(), message.as_str(), position),
            ("42501", "permission denied for type ve3", None),
            "{sql}"
        );
    }
}

/// A view a 9.1.0 log holds, made under `SET ROLE` with a cast to a type whose USAGE was revoked,
/// replays as the role that made it. 9.1.0 kept no type privileges (the REVOKE changed nothing);
/// revoked now, the same view by the same role is refused, and the replayed ones stay across a
/// restart. The fixture is the log 9.1.0 left when killed after:
///
/// ```text
///   CREATE ROLE vr;  GRANT CREATE ON SCHEMA public TO vr
///   CREATE TYPE ve AS ENUM ('a');  REVOKE USAGE ON TYPE ve FROM PUBLIC
///   SET ROLE vr
///   CREATE VIEW vw AS SELECT 1 AS a WHERE NULL::ve IS NULL
///   CREATE VIEW vw2 AS SELECT count(*) AS n FROM (SELECT NULL::ve AS x) s
///   RESET ROLE
///   CREATE TABLE after_view (a int);  INSERT INTO after_view VALUES (1)
/// ```
#[test]
fn an_older_release_view_casting_to_a_type_without_usage_replays() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution/910-wal-view-type-usage");
    let dir = unique_dir();
    crate::e2e_comments_920::copy_dir(&fixture, &dir);
    let (child, mut s) = start(&dir);
    let owners = "SELECT string_agg(relname || ':' || pg_get_userbyid(relowner), ',' \
                  ORDER BY relname) FROM pg_class WHERE relname IN ('vw', 'vw2', 'after_view')";
    assert_eq!(rows(&mut s, owners), "after_view:admin,vw:vr,vw2:vr\n");
    assert_eq!(rows(&mut s, "SELECT a FROM vw"), "1\n");
    assert_eq!(rows(&mut s, "SELECT a FROM after_view"), "1\n");
    ok(&mut s, "REVOKE USAGE ON TYPE ve FROM PUBLIC");
    ok(&mut s, "SET ROLE vr");
    let e = err(
        &mut s,
        "CREATE VIEW vw3 AS SELECT 1 AS a WHERE NULL::ve IS NULL",
    );
    assert!(e.contains("permission denied for type ve"), "{e}");
    let child = crate::e2e_drop_column_920::across_restarts(&dir, child, |s| {
        assert_eq!(rows(s, owners), "after_view:admin,vw:vr,vw2:vr\n");
        assert_eq!(rows(s, "SELECT n FROM vw2"), "1\n");
    });
    drop(crate::common::ChildGuard(child));
}
