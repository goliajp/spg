//! 9.2.0 — a MySQL recursive CTE takes its columns' types from its
//! non-recursive term, as MySQL 9.7 does: a computed integer there (`select
//! 1`) is a BIGINT, one read from an INT column an INT, and each row the
//! recursive term makes is read into those types, a value out of range
//! being MySQL's 1264. SPG refused `select 1 union all select n + 1` ("type
//! mismatch in column n: expected INT, got BIGINT"), as `n + 1` is a BIGINT
//! in a MySQL session.

use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, err_of, exec_ok, query_rows, spawn};

fn column(s: &mut std::net::TcpStream, sql: &str) -> Vec<String> {
    (query_rows(s, sql).into_iter())
        .map(|r| r[0].clone().unwrap_or_else(|| "NULL".into()))
        .collect()
}

#[test]
fn a_recursive_cte_runs_in_its_first_terms_types() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "rc");
    for (sql, want) in [
        (
            "with recursive r(n) as (select 1 union all select n + 1 from r where n < 3) \
             select n from r",
            &["1", "2", "3"][..],
        ),
        (
            "with recursive f(a, b) as (select 0, 1 union all select b, a + b from f \
             where a < 20) select a from f",
            &["0", "1", "1", "2", "3", "5", "8", "13", "21"][..],
        ),
        (
            "with recursive q(n) as (select 1 union select n + 1 from q where n < 3) \
             select sum(n) from q",
            &["6"][..],
        ),
        // `select 1` is a BIGINT: ten billion fits
        (
            "with recursive r(n) as (select 1 union all select n * 100000 from r \
             where n < 100000000) select n from r",
            &["1", "100000", "10000000000"][..],
        ),
    ] {
        assert_eq!(column(&mut s, sql), want, "{sql}");
    }
    // a recursive term over a join reads its rows into the first term's types too
    exec_ok(&mut s, "create table e (id int not null, parent int)");
    exec_ok(
        &mut s,
        "insert into e values (1, null), (2, 1), (3, 2), (4, 1)",
    );
    assert_eq!(
        column(
            &mut s,
            "with recursive r(n) as (select id from e where parent is null union all \
             select e.id + 0 from e join r on e.parent = r.n) select n from r order by n"
        ),
        ["1", "2", "3", "4"]
    );
    // an INT column does not
    exec_ok(&mut s, "create table ri (i int not null)");
    exec_ok(&mut s, "insert into ri values (1)");
    let (code, _, msg) = err_of(
        &mut s,
        "with recursive r(n) as (select i from ri union all select n * 100000 from r \
         where n < 100000000) select n from r",
    );
    assert_eq!(
        (code, msg.as_str()),
        (1264, "Out of range value for column 'n' at row 1")
    );
}
