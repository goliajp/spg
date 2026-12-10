//! Every write that changes a materialized view's base table reaches the
//! view's next REFRESH, and only writes that commit do. Answers are
//! PostgreSQL 18.6's.

use crate::harness_920::check;

#[test]
fn a_self_join_refreshes_from_both_sides() {
    check(SELF_JOIN);
}

#[test]
fn a_view_over_a_view_sees_its_refresh() {
    check(VIEW_OVER_VIEW);
}

const VIEW_OVER_VIEW: &[(&str, &str)] = &[
    ("create table t (a int)", "CREATE TABLE"),
    ("insert into t values (1)", "INSERT 0 1"),
    ("create materialized view m1 as select a from t", "SELECT 1"),
    (
        "create materialized view m2 as select a from m1",
        "SELECT 1",
    ),
    ("refresh materialized view m2", "REFRESH MATERIALIZED VIEW"),
    ("insert into t values (2)", "INSERT 0 1"),
    ("refresh materialized view m1", "REFRESH MATERIALIZED VIEW"),
    ("refresh materialized view m2", "REFRESH MATERIALIZED VIEW"),
    ("select string_agg(a::text, ',' order by a) from m2", "1,2"),
    ("insert into t values (3)", "INSERT 0 1"),
    ("refresh materialized view m1", "REFRESH MATERIALIZED VIEW"),
    ("refresh materialized view m2", "REFRESH MATERIALIZED VIEW"),
    (
        "select string_agg(a::text, ',' order by a) from m2",
        "1,2,3",
    ),
];

#[test]
fn a_merge_reaches_the_next_refresh() {
    check(MERGE);
}

#[test]
fn a_foreign_key_action_reaches_the_next_refresh() {
    check(FK_ACTIONS);
}

const MERGE: &[(&str, &str)] = &[
    ("create table u (a int)", "CREATE TABLE"),
    ("insert into u values (1)", "INSERT 0 1"),
    ("create materialized view mu as select a from u", "SELECT 1"),
    ("refresh materialized view mu", "REFRESH MATERIALIZED VIEW"),
    (
        "merge into u using (values (3)) v(a) on false when not matched then insert values (v.a)",
        "MERGE 1",
    ),
    ("refresh materialized view mu", "REFRESH MATERIALIZED VIEW"),
    ("select string_agg(a::text, ',' order by a) from mu", "1,3"),
];

const FK_ACTIONS: &[(&str, &str)] = &[
    ("create table p (id int primary key)", "CREATE TABLE"),
    (
        "create table c (id int, pid int references p (id) on delete cascade)",
        "CREATE TABLE",
    ),
    (
        "create table c2 (id int, pid int references p (id) on delete set null)",
        "CREATE TABLE",
    ),
    ("insert into p values (1), (2)", "INSERT 0 2"),
    ("insert into c values (10, 1), (20, 2)", "INSERT 0 2"),
    ("insert into c2 values (10, 1), (20, 2)", "INSERT 0 2"),
    (
        "create materialized view mc as select id, pid from c",
        "SELECT 2",
    ),
    (
        "create materialized view mc2 as select id, pid from c2",
        "SELECT 2",
    ),
    ("refresh materialized view mc", "REFRESH MATERIALIZED VIEW"),
    ("refresh materialized view mc2", "REFRESH MATERIALIZED VIEW"),
    ("delete from p where id = 1", "DELETE 1"),
    ("refresh materialized view mc", "REFRESH MATERIALIZED VIEW"),
    ("refresh materialized view mc2", "REFRESH MATERIALIZED VIEW"),
    (
        "select string_agg(id::text || ':' || coalesce(pid::text, 'null'), ',' order by id) from mc",
        "20:2",
    ),
    (
        "select string_agg(id::text || ':' || coalesce(pid::text, 'null'), ',' order by id) from mc2",
        "10:null,20:2",
    ),
];

#[test]
fn a_truncate_reaches_the_next_refresh() {
    check(TRUNCATE);
}

#[test]
fn a_copy_reaches_the_next_refresh() {
    let mut e = spg_engine::Engine::new();
    for sql in [
        "CREATE TABLE cp (a int)",
        "INSERT INTO cp VALUES (1)",
        "CREATE MATERIALIZED VIEW mcp AS SELECT a FROM cp",
        "REFRESH MATERIALIZED VIEW mcp",
    ] {
        e.execute(sql).expect(sql);
    }
    let opts = spg_sql::ast::CopyOptions::default();
    e.copy_from_buffer("cp", None, &opts, "5\n6\n").unwrap();
    e.execute("REFRESH MATERIALIZED VIEW mcp").unwrap();
    match e.execute("SELECT string_agg(a::text, ',' ORDER BY a) FROM mcp") {
        Ok(spg_engine::QueryResult::Rows { rows, .. }) => {
            assert_eq!(spg_engine::eval::value_to_text(&rows[0].values[0]), "1,5,6")
        }
        other => panic!("{other:?}"),
    }
}

const TRUNCATE: &[(&str, &str)] = &[
    ("create table w (a int)", "CREATE TABLE"),
    ("insert into w values (1)", "INSERT 0 1"),
    ("create materialized view mw as select a from w", "SELECT 1"),
    ("refresh materialized view mw", "REFRESH MATERIALIZED VIEW"),
    ("truncate w", "TRUNCATE TABLE"),
    ("insert into w values (4)", "INSERT 0 1"),
    ("refresh materialized view mw", "REFRESH MATERIALIZED VIEW"),
    ("select string_agg(a::text, ',' order by a) from mw", "4"),
];

const SELF_JOIN: &[(&str, &str)] = &[
    ("create table j (a int)", "CREATE TABLE"),
    ("insert into j values (1), (1)", "INSERT 0 2"),
    (
        "create materialized view mj as select x.a from j x join j y on x.a = y.a",
        "SELECT 4",
    ),
    ("refresh materialized view mj", "REFRESH MATERIALIZED VIEW"),
    ("select count(*) from mj", "4"),
    ("insert into j values (1)", "INSERT 0 1"),
    ("refresh materialized view mj", "REFRESH MATERIALIZED VIEW"),
    ("select count(*) from mj", "9"),
];
