//! The branches of a set operation, and an ARRAY's or a COALESCE's inputs,
//! share the one type PostgreSQL 18.6 resolves them to: a type of the same
//! category the first casts to implicitly and that does not cast back
//! (`integer[]` and `bigint[]` are `bigint[]`, `time` and `timetz` are
//! `timetz`), nested and unread or at the top. Expected values are
//! PostgreSQL 18.6's.

use super::refused;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn branches_of_one_category_share_its_common_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE s1 (ia int[], va varchar[], tm time, j json, bo bool)",
        "INSERT INTO s1 VALUES ('{1}', '{a}', '10:00', '{}', true)",
        "CREATE TABLE s2 (ba bigint[], ta text[], tz timetz, jb jsonb, i8 int8)",
        "INSERT INTO s2 VALUES ('{2}', '{b}', '10:00+02', '{}', 2)",
        "CREATE TABLE s3 (ch char(3), d date)",
        "INSERT INTO s3 VALUES ('x', '2020-01-01')",
        "CREATE TABLE s4 (nm name, tsz timestamptz)",
        "INSERT INTO s4 VALUES ('nm', '2020-01-01 00:00+00')",
        "SET TIME ZONE 'UTC'",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT count(*) FROM (SELECT ia FROM s1 UNION ALL SELECT ba FROM s2) q",
            "2",
        ),
        (
            "SELECT count(*) FROM (SELECT va FROM s1 UNION ALL SELECT ta FROM s2) q",
            "2",
        ),
        (
            "SELECT count(*) FROM (SELECT tm FROM s1 UNION ALL SELECT tz FROM s2) q",
            "2",
        ),
        (
            "SELECT count(*) FROM (SELECT ARRAY[ia, ba] x FROM s1, s2) q",
            "1",
        ),
        (
            "SELECT count(*) FROM (SELECT coalesce(tm, tz) x FROM s1, s2) q",
            "1",
        ),
        (
            "SELECT ia FROM s1 UNION ALL SELECT ba FROM s2 ORDER BY 1",
            "{1},{2}",
        ),
        (
            "SELECT tm FROM s1 UNION ALL SELECT tz FROM s2 ORDER BY 1",
            "10:00:00+02,10:00:00+00",
        ),
        ("SELECT ARRAY[ia, ba] FROM s1, s2", "{{1},{2}}"),
        // a pair SPG matched itself takes the rule's type too
        (
            "SELECT ch FROM s3 UNION ALL SELECT nm FROM s4 ORDER BY 1",
            "nm,x",
        ),
        (
            "SELECT d FROM s3 UNION ALL SELECT tsz FROM s4 ORDER BY 1",
            "2020-01-01 00:00:00+00,2020-01-01 00:00:00+00",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    for (sql, message) in [
        (
            "SELECT count(*) FROM (SELECT j FROM s1 UNION ALL SELECT jb FROM s2) q",
            "UNION could not convert type jsonb to json",
        ),
        (
            "SELECT count(*) FROM (SELECT bo FROM s1 UNION ALL SELECT i8 FROM s2) q",
            "UNION types boolean and bigint cannot be matched",
        ),
        (
            "SELECT j FROM s1 UNION ALL SELECT jb FROM s2",
            "UNION could not convert type jsonb to json",
        ),
        (
            "SELECT bo FROM s1 UNION ALL SELECT i8 FROM s2",
            "UNION types boolean and bigint cannot be matched",
        ),
        (
            "SELECT count(*) FROM (SELECT ia FROM s1 UNION ALL SELECT ta FROM s2) q",
            "UNION could not convert type text[] to integer[]",
        ),
    ] {
        refused(&mut s, sql, "42804", message);
    }
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
}
