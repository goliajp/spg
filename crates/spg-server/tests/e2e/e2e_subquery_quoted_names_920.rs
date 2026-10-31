//! 9.2.0 — a bare name in a subquery reads the outer column when the
//! subquery's own table has only a quoted `"V"`, as on PostgreSQL 18.6:
//! an unquoted `v` never names a quoted `"V"`. SPG compared the subquery's
//! own column names without case and failed with `column "v" does not
//! exist`. Under MySQL, column names do compare without case, so the same
//! `v` there names the subquery's own backticked `V`, as on MySQL 9.7.2.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_mysqlwire_query::{auth_open_mode, exec_ok, query_rows, spawn};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_unquoted_name_in_a_subquery_skips_a_quoted_capital() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create table t(k int, v int)");
    ok(&mut s, "create table q(\"V\" text)");
    ok(&mut s, "insert into t values (1,10),(1,20),(2,30)");
    ok(&mut s, "insert into q values ('x')");
    for (sql, want) in [
        (
            "select (select v from q) from t order by 1",
            vec!["10", "20", "30"],
        ),
        ("select (select \"V\" from q) from t", vec!["x", "x", "x"]),
        (
            "select k from t where exists (select 1 from q where v > 0) order by 1",
            vec!["1", "1", "2"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
}

#[test]
fn a_mysql_subquery_names_its_own_column_in_any_case() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    for sql in [
        "create table t(k int, v int)",
        "create table q(`V` int)",
        "insert into t values (1,10),(2,30)",
        "insert into q values (7)",
    ] {
        exec_ok(&mut s, sql);
    }
    let cells = |s: &mut std::net::TcpStream, sql: &str| -> Vec<String> {
        query_rows(s, sql)
            .into_iter()
            .map(|r| {
                r.into_iter()
                    .map(Option::unwrap)
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect()
    };
    assert_eq!(
        cells(&mut s, "select (select v from q) from t order by 1"),
        ["7", "7"]
    );
    assert_eq!(
        cells(
            &mut s,
            "select k from t where exists (select 1 from q where v = 7) order by 1"
        ),
        ["1", "2"]
    );
    assert_eq!(
        cells(
            &mut s,
            "select k from t where exists (select 1 from q where v = 10)"
        ),
        Vec::<String>::new()
    );
    // a grouped query reads the subquery's own column, not the ungrouped
    // outer one
    for sql in [
        "select k, (select v from q) from t group by k order by 1",
        "select k, (select max(v) from q) from t group by k order by 1",
    ] {
        assert_eq!(cells(&mut s, sql), ["1|7", "2|7"], "{sql}");
    }
    assert_eq!(
        cells(
            &mut s,
            "select k from t group by k having exists (select 1 from q where v = 7) order by 1"
        ),
        ["1", "2"]
    );
}
