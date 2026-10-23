//! 9.2.0 — the large-object functions where PostgreSQL 18.6 runs them: in
//! a derived table, a CTE, a scalar, EXISTS or IN subquery, correlated or
//! not (SPG answered `function lo_get(integer) does not exist`). A read
//! sees the objects as the statement found them, and a statement that
//! fails, or a transaction rolled back, takes its changes back: SPG kept
//! them, a ROLLBACK included, so a failed `lo_unlink` lost the object.
//! A FROM-less SELECT runs its calls only when its filter holds (SPG ran
//! them under `WHERE false`), and a Describe names their types.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

fn refused(s: &mut std::net::TcpStream, sql: &str) -> (String, String) {
    let msgs = query(s, sql);
    let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
    (field(&e.body, b'C').unwrap(), field(&e.body, b'M').unwrap())
}

#[test]
fn large_object_calls_run_in_subqueries() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(
        &mut s,
        "select lo_from_bytea(5001, 'one'), lo_from_bytea(5002, 'two')",
    );
    for (sql, want) in [
        (
            "select count(*) from (select lo_unlink(oid) from pg_largeobject_metadata \
             where oid = 5002) x",
            "1",
        ),
        ("select count(*) from pg_largeobject_metadata", "1"),
        ("select * from (select lo_get(5001) as b) s", "\\x6f6e65"),
        (
            "with w as (select lo_get(5001) as b) select b from w",
            "\\x6f6e65",
        ),
        ("select (select lo_get(5001))", "\\x6f6e65"),
        ("select 1 where (select lo_get(5001)) = '\\x6f6e65'", "1"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "create table d (b bytea, o oid)");
    ok(&mut s, "insert into d select lo_get(5001), 5001");
    for (sql, want) in [
        ("select b, o from d", "\\x6f6e65|5001"),
        (
            "select count(*) from (select lo_create(0) as n from generate_series(1, 3)) x",
            "3",
        ),
        ("select count(*) from pg_largeobject_metadata", "4"),
        ("select o, (select lo_get(d.o)) from d", "5001|\\x6f6e65"),
        ("select count(*) from (select lo_get(o) from d) s", "1"),
        (
            "select o from d where exists (select 1 where lo_get(d.o) = '\\x6f6e65')",
            "5001",
        ),
        (
            "select o from d where o in \
             (select oid from pg_largeobject_metadata where lo_get(oid) = '\\x6f6e65')",
            "5001",
        ),
        (
            "with u as (select lo_unlink(oid) as r from pg_largeobject_metadata \
             where oid <> 5001) select count(*) from u",
            "3",
        ),
        ("select n from (select lo_unlink(5001) as n) x", "1"),
        ("select count(*) from pg_largeobject_metadata", "0"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "create table log (n int)");
    ok(
        &mut s,
        "create function bump() returns int language plpgsql as \
         $$ begin insert into log values (1); return 1; end $$",
    );
    assert_eq!(
        one(&mut s, "select count(*) from (select bump() from d) x"),
        "1"
    );
    assert_eq!(one(&mut s, "select (select bump())"), "1");
    assert_eq!(one(&mut s, "select count(*) from log"), "2");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_read_sees_the_large_objects_as_the_statement_found_them() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "select lo_from_bytea(5001, 'one')");
    for (sql, oid) in [
        ("select lo_create(7101), lo_get(7101)", 7101),
        ("select lo_from_bytea(7102, 'x'), lo_get(7102)", 7102),
        ("select lo_open(lo_create(7108), 262144)", 7108),
    ] {
        let want = format!("large object {oid} does not exist");
        assert_eq!(refused(&mut s, sql), ("42704".into(), want), "{sql}");
    }
    for (sql, want) in [
        ("select lo_unlink(5001), lo_get(5001)", "1|\\x6f6e65"),
        ("select lo_from_bytea(5001, 'one')", "5001"),
        (
            "select lo_get(5001), lo_put(5001, 0, 'Z'), lo_get(5001)",
            "\\x6f6e65||\\x6f6e65",
        ),
        ("select lo_get(5001)", "\\x5a6e65"),
        (
            "select lo_put(7109, 0, 'x') from (select lo_create(7109)) s",
            "",
        ),
        ("select lo_get(7109)", "\\x78"),
        ("select lo_create(0) > 8000", "t"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "create table docs (id int, lo oid)");
    ok(&mut s, "insert into docs values (1, 5001)");
    let sql = "update docs set lo = lo_from_bytea(7107, 'r') returning id, lo_get(lo)";
    let want = ("42704".into(), "large object 7107 does not exist".into());
    assert_eq!(refused(&mut s, sql), want);
    assert_eq!(one(&mut s, "select lo_get(lo) from docs"), "\\x5a6e65");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_failed_statement_or_a_rollback_takes_large_object_changes_back() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "select lo_from_bytea(7400, 'z')");
    ok(&mut s, "comment on large object 7400 is 'kept'");
    let kept = "select lomowner, obj_description(oid, 'pg_largeobject') \
                from pg_largeobject_metadata where oid = 7400";
    let before = one(&mut s, kept);
    assert!(before.ends_with("|kept"), "{before}");
    for sql in [
        "select lo_from_bytea(7201, 'x'), 1 / 0",
        "select lo_unlink(7400), 1 / 0",
        "select lo_put(7400, 0, 'Q'), 1 / 0",
    ] {
        assert_eq!(refused(&mut s, sql).0, "22012", "{sql}");
    }
    let count = "select count(*) from pg_largeobject_metadata";
    assert_eq!(one(&mut s, count), "1");
    assert_eq!(one(&mut s, "select lo_get(7400)"), "\\x7a");
    assert_eq!(one(&mut s, kept), before);
    for sql in [
        "begin",
        "select lo_from_bytea(7500, 'w')",
        "select lo_unlink(7400)",
        "rollback",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, count), "1");
    assert_eq!(one(&mut s, "select lo_get(7400)"), "\\x7a");
    for sql in [
        "begin",
        "select lo_put(7400, 0, 'B')",
        "select lo_from_bytea(7700, 'c')",
        "savepoint s",
        "select lo_from_bytea(7701, 'd')",
        "rollback to savepoint s",
        "commit",
    ] {
        ok(&mut s, sql);
    }
    let oids = "select string_agg(oid::text, ',' order by oid) from pg_largeobject_metadata";
    assert_eq!(one(&mut s, oids), "7400,7700");
    assert_eq!(one(&mut s, "select lo_get(7400)"), "\\x42");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_from_less_select_runs_its_calls_only_when_its_filter_holds() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let calls = "select lo_from_bytea(7901, 'x'), lo_put(7901, 0, 'y'), lo_get(7901), \
                 lo_create(7902)::int + 1 as n where false";
    let shape: Vec<(String, u32)> = [
        ("lo_from_bytea", 26),
        ("lo_put", 2278),
        ("lo_get", 17),
        ("n", 23),
    ]
    .into_iter()
    .map(|(n, t)| (n.to_string(), t))
    .collect();
    assert_eq!(
        crate::e2e_user_type_wire_920::described(&mut s, calls),
        [26, 2278, 17, 23]
    );
    assert_eq!(
        crate::e2e_array_type_oids_v7400::row_description(&mut s, calls),
        shape
    );
    ok(
        &mut s,
        "create function fv(int) returns void language sql as 'select 1'",
    );
    assert_eq!(
        crate::e2e_user_type_wire_920::described(&mut s, "select fv(1)"),
        [2278]
    );
    ok(&mut s, "create table t (id int, lo oid)");
    for sql in [
        "select lo_from_bytea(7903, 'q') where lo_create(7904) = 7904",
        "select lo_from_bytea(7905, 'q') where lo_create(7906) = 0",
        "insert into t select 3, lo_from_bytea(7703, 'x') where false",
        "insert into t select 4, lo_from_bytea(7704, 'x') where lo_create(7705) = 7705",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(&mut s, "select string_agg(id || ':' || lo, ',') from t"),
        "4:7704"
    );
    let oids = "select string_agg(oid::text, ',' order by oid) from pg_largeobject_metadata";
    assert_eq!(one(&mut s, oids), "7704,7705,7903,7904,7906");
    child.kill().unwrap();
    child.wait().unwrap();
}
