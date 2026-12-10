//! Every write that changes a materialized view's base table reaches the
//! view's next REFRESH, and only writes that commit do. Answers are
//! PostgreSQL 18.6's.

use spg_engine::{Engine, QueryResult};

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
    // a table emptied because CASCADE or its partitioned parent took it along
    ("create table tp (a int primary key)", "CREATE TABLE"),
    ("create table tc (a int references tp)", "CREATE TABLE"),
    ("insert into tp values (1), (2)", "INSERT 0 2"),
    ("insert into tc values (1)", "INSERT 0 1"),
    (
        "create materialized view mtc as select a from tc",
        "SELECT 1",
    ),
    ("refresh materialized view mtc", "REFRESH MATERIALIZED VIEW"),
    ("truncate tp cascade", "TRUNCATE TABLE"),
    ("insert into tp values (2)", "INSERT 0 1"),
    ("insert into tc values (2)", "INSERT 0 1"),
    ("refresh materialized view mtc", "REFRESH MATERIALIZED VIEW"),
    ("select string_agg(a::text, ',' order by a) from mtc", "2"),
    (
        "create table pp (a int) partition by range (a)",
        "CREATE TABLE",
    ),
    (
        "create table pp1 partition of pp for values from (0) to (10)",
        "CREATE TABLE",
    ),
    ("insert into pp values (1)", "INSERT 0 1"),
    (
        "create materialized view mpp as select a from pp1",
        "SELECT 1",
    ),
    ("refresh materialized view mpp", "REFRESH MATERIALIZED VIEW"),
    ("truncate pp", "TRUNCATE TABLE"),
    ("insert into pp values (2)", "INSERT 0 1"),
    ("refresh materialized view mpp", "REFRESH MATERIALIZED VIEW"),
    ("select string_agg(a::text, ',' order by a) from mpp", "2"),
];

#[test]
fn a_rolled_back_write_never_reaches_the_view() {
    check(ROLLBACK);
}

#[test]
fn another_connection_refreshes_only_committed_rows() {
    let mut root = Engine::new();
    root.detach_world();
    let (mut a, mut b) = (root.connect(), root.connect());
    for sql in [
        "CREATE TABLE r (a int)",
        "INSERT INTO r VALUES (1)",
        "CREATE MATERIALIZED VIEW mr AS SELECT a FROM r",
        "REFRESH MATERIALIZED VIEW mr",
    ] {
        a.enter_write().execute(sql).expect(sql);
    }
    for (end, v, after) in [("COMMIT", 99, "1,99"), ("ROLLBACK", 98, "1,99")] {
        let tx = a.alloc_tx_id();
        a.enter_write().execute_in("BEGIN", tx).unwrap();
        let insert = format!("INSERT INTO r VALUES ({v})");
        a.enter_write().execute_in(&insert, tx).unwrap();
        assert_eq!(
            refreshed(&mut b),
            if end == "COMMIT" { "1" } else { "1,99" }
        );
        a.enter_write().execute_in(end, tx).unwrap();
        assert_eq!(refreshed(&mut b), after, "after {end}");
    }
    // the truncate's held changes cannot replay over what B refreshed meanwhile
    let tx = a.alloc_tx_id();
    for sql in ["BEGIN", "TRUNCATE r", "INSERT INTO r VALUES (5)"] {
        a.enter_write().execute_in(sql, tx).expect(sql);
    }
    assert_eq!(refreshed(&mut b), "1,99");
    a.enter_write().execute_in("COMMIT", tx).unwrap();
    assert_eq!(refreshed(&mut b), "5");
}

/// A transaction writing in place, whose COMMIT the host splits to run next to
/// readers, commits when a view over its table was registered while it ran:
/// handing its changes to the view writes the database, which the read
/// section the split COMMIT ends in cannot.
#[test]
fn a_split_commit_over_a_view_registered_meanwhile_commits() {
    let mut root = Engine::new();
    root.detach_world();
    let (mut a, mut b) = (root.connect(), root.connect());
    for sql in ["CREATE TABLE r (a int)", "INSERT INTO r VALUES (1)"] {
        a.enter_write().execute(sql).expect(sql);
    }
    let tx = a.alloc_tx_id();
    a.enter_read().execute_in("BEGIN", tx).unwrap();
    a.begin_row_redo(tx);
    for sql in [
        "SAVEPOINT s",
        "INSERT INTO r VALUES (2)",
        "ROLLBACK TO SAVEPOINT s",
        "INSERT INTO r VALUES (3)",
    ] {
        a.enter_write().execute_in(sql, tx).expect(sql);
    }
    b.enter_write()
        .execute("CREATE MATERIALIZED VIEW mr AS SELECT a FROM r")
        .unwrap();
    // as the host does: a split COMMIT is finished in its read section, one
    // that must run alone is run again alone
    let split = {
        let mut s = a.enter_read();
        s.request_split_commit();
        let got = s.execute_in("COMMIT", tx);
        if got.is_ok() && s.commit_prepared() {
            s.finish_prepared_commit().unwrap();
        }
        got
    };
    match split {
        Ok(_) => {}
        Err(spg_engine::EngineError::NeedsWriteSection) => {
            a.enter_write().execute_in("COMMIT", tx).unwrap();
        }
        Err(e) => panic!("{e:?}"),
    }
    assert_eq!(refreshed(&mut b), "1,3");
}

/// The view's rows once this connection refreshes it.
fn refreshed(e: &mut Engine) -> String {
    let mut w = e.enter_write();
    w.execute("REFRESH MATERIALIZED VIEW mr").unwrap();
    match w.execute("SELECT string_agg(a::text, ',' ORDER BY a) FROM mr") {
        Ok(QueryResult::Rows { rows, .. }) => spg_engine::eval::value_to_text(&rows[0].values[0]),
        other => panic!("{other:?}"),
    }
}

const ROLLBACK: &[(&str, &str)] = &[
    ("create table r (a int)", "CREATE TABLE"),
    ("insert into r values (1)", "INSERT 0 1"),
    ("create materialized view mr as select a from r", "SELECT 1"),
    ("refresh materialized view mr", "REFRESH MATERIALIZED VIEW"),
    ("begin", "BEGIN"),
    ("insert into r values (99)", "INSERT 0 1"),
    ("rollback", "ROLLBACK"),
    ("refresh materialized view mr", "REFRESH MATERIALIZED VIEW"),
    ("select string_agg(a::text, ',' order by a) from mr", "1"),
    ("begin", "BEGIN"),
    ("insert into r values (2)", "INSERT 0 1"),
    ("savepoint s", "SAVEPOINT"),
    ("insert into r values (98)", "INSERT 0 1"),
    ("rollback to savepoint s", "ROLLBACK"),
    ("commit", "COMMIT"),
    ("refresh materialized view mr", "REFRESH MATERIALIZED VIEW"),
    ("select string_agg(a::text, ',' order by a) from mr", "1,2"),
    ("begin", "BEGIN"),
    ("insert into r values (3)", "INSERT 0 1"),
    ("refresh materialized view mr", "REFRESH MATERIALIZED VIEW"),
    ("commit", "COMMIT"),
    ("refresh materialized view mr", "REFRESH MATERIALIZED VIEW"),
    (
        "select string_agg(a::text, ',' order by a) from mr",
        "1,2,3",
    ),
    ("begin", "BEGIN"),
    ("delete from r where a = 1", "DELETE 1"),
    ("rollback", "ROLLBACK"),
    ("refresh materialized view mr", "REFRESH MATERIALIZED VIEW"),
    (
        "select string_agg(a::text, ',' order by a) from mr",
        "1,2,3",
    ),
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
