//! 9.2.0 — ANALYZE and VACUUM (ANALYZE) of a list. Outside a transaction
//! block PostgreSQL 18.6 does each relation in a transaction of its own,
//! so those before one whose column list is refused stay done; SPG rolled
//! them back. A column list now measures only its columns, and VACUUM
//! (ANALYZE) vacuums a relation as it comes to it, not the whole list
//! first. Expected values are PostgreSQL's.

use crate::e2e_drop_column_920::{across_restarts, err, one, reconnect, start};
use crate::e2e_table_locks_920::{ok, unique_dir};
use crate::e2e_utility_wire_shape_v7411::parse_describe_execute;

const ANALYZED: &str = "SELECT string_agg(relname, ' ' ORDER BY relname) FROM pg_stat_user_tables \
                        WHERE last_analyze IS NOT NULL";

#[test]
fn what_came_before_a_refused_list_stays_done() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE va (b int)",
        "CREATE TABLE \"V c\" (a int, b int)",
        "CREATE TABLE vd (d int)",
        "CREATE TABLE ve (e int)",
        "CREATE TABLE vf (f int)",
        "CREATE TABLE vg (g int)",
        "INSERT INTO \"V c\" VALUES (1, 1), (2, 1)",
        "INSERT INTO ve VALUES (1), (2)",
        "INSERT INTO vf VALUES (1), (2)",
    ] {
        ok(&mut s, sql);
    }
    // a missing name fails before any work; a block reports what it analysed, rolled back or not
    err(&mut s, "ANALYZE vd, nosuch, va (nope)");
    err(&mut s, "ANALYZE va (nope), vd");
    ok(&mut s, "BEGIN");
    err(&mut s, "ANALYZE vg, va (nope)");
    ok(&mut s, "ROLLBACK");
    assert_eq!(one(&mut s, ANALYZED), "vg");
    ok(&mut s, "DROP TABLE vg");
    let e = err(&mut s, "/* c */ ANALYZE \"V c\" (b), va (nope), vd");
    assert!(
        e.contains("column \"nope\" of relation \"va\" does not exist"),
        "{e}"
    );
    assert_eq!(one(&mut s, ANALYZED), "V c");
    err(&mut s, "VACUUM (ANALYZE) ve, va (nope), vd");
    let vacuumed = "SELECT string_agg(relname, ' ' ORDER BY relname) FROM pg_stat_user_tables \
                    WHERE last_vacuum IS NOT NULL AND relname <> 'va'";
    assert_eq!(one(&mut s, vacuumed), "ve");
    // and over the extended protocol
    let _ = parse_describe_execute(&mut reconnect(&dir), "ANALYZE vf, va (nope)");
    assert_eq!(one(&mut s, ANALYZED), "V c ve vf");
    let child = across_restarts(&dir, child, |s| {
        let measured = "SELECT string_agg(tablename || '.' || attname, ' ' ORDER BY tablename) \
                        FROM pg_stats WHERE schemaname = 'public'";
        assert_eq!(one(s, measured), "V c.b ve.e vf.f");
    });
    let _guard = crate::common::ChildGuard(child);
}

#[test]
fn a_column_list_leaves_the_rest_and_the_count() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "CREATE TABLE ad (a int, b int)");
    ok(
        &mut s,
        "INSERT INTO ad SELECT g, g % 3 FROM generate_series(1, 30) g",
    );
    ok(&mut s, "ANALYZE ad (b)");
    let counts = "SELECT n_mod_since_analyze || ' ' || analyze_count FROM pg_stat_user_tables \
                  WHERE relname = 'ad'";
    let stats = "SELECT string_agg(attname || ' ' || n_distinct, ', ' ORDER BY attname) \
                 FROM pg_stats WHERE tablename = 'ad'";
    assert_eq!(one(&mut s, counts), "30 1");
    assert_eq!(one(&mut s, stats), "b 3");
    ok(&mut s, "ANALYZE ad");
    assert_eq!(one(&mut s, counts), "0 2");
    assert_eq!(one(&mut s, stats), "a -1, b 3");
    ok(&mut s, "UPDATE ad SET b = 1");
    ok(&mut s, "ANALYZE ad (b)");
    assert_eq!(one(&mut s, stats), "a -1, b 1");
}
