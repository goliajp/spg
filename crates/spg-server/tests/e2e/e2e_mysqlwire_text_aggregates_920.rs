//! 9.2.0 — MySQL sums, averages and takes the deviation or variance of
//! strings: each string is read as a DOUBLE, its leading number, with
//! warning 1292 for what follows it, and the answer is a DOUBLE column, as
//! MySQL 9.7 answers `sum(s)` over a VARCHAR, `avg(c)` over a CHAR and
//! `sum('12')` over a literal. SPG refused all of these as functions that
//! do not exist.

use crate::e2e_mysqlwire_column_meta_920::defs;
use crate::e2e_mysqlwire_query::{
    auth_open_mode, auth_open_mode_with_db, exec_ok, query_rows, query_scalar, spawn,
};

fn rows(s: &mut std::net::TcpStream, sql: &str) -> Vec<Vec<String>> {
    query_rows(s, sql)
        .into_iter()
        .map(|r| {
            r.into_iter()
                .map(|v| v.unwrap_or_else(|| "NULL".into()))
                .collect()
        })
        .collect()
}

#[test]
fn strings_are_summed_as_doubles() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "ta");
    exec_ok(&mut s, "create table t (g int, s varchar(10), c char(5))");
    exec_ok(
        &mut s,
        "insert into t values (1, '1', '1.5'), (1, '3x', '-1e2'), (2, null, '2')",
    );
    let all = "select sum(s), avg(s), var_pop(s), std(s), sum('12'), avg('1.5') from t";
    assert_eq!(rows(&mut s, all), [["4", "2", "1", "1", "36", "1.5"]]);
    let warned = rows(&mut s, "show warnings");
    assert!(
        warned
            .iter()
            .any(|w| w[1] == "1292" && w[2] == "Truncated incorrect DOUBLE value: '3x'"),
        "{warned:?}"
    );
    let shown: Vec<(u8, u32)> = defs(&mut s, all)
        .into_iter()
        .map(|(_, _, len, ty, _, _)| (ty, len))
        .collect();
    assert_eq!(shown, [(5, 23); 6]);
    assert_eq!(
        rows(
            &mut s,
            "select g, sum(c), avg(c) from t group by g having sum(c) < 0 order by avg(c)"
        ),
        [["1", "-98.5", "-49.25"]]
    );
    assert_eq!(
        rows(
            &mut s,
            "select sum(s) over (partition by g) from t order by g"
        ),
        [["4"], ["4"], ["NULL"]]
    );
    assert_eq!(
        rows(
            &mut s,
            "select (select sum(s) from t u where u.g = t.g) from t where g = 1 \
             union all select avg(c) from t where g = 2"
        ),
        [["4"], ["4"], ["2"]]
    );
    let nested = "with w as (select sum(s) a from t) select a, b, q from w, \
                  (select avg(c) b from t where g = 1) d, (select sum(q) q from (select s q from t) e) f";
    assert_eq!(rows(&mut s, nested), [["4", "-49.25", "4"]]);
}

#[test]
fn group_concat_preserves_decimal_scale() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "CREATE TABLE amounts (id INT, amount DECIMAL(6,2))");
    exec_ok(
        &mut s,
        "INSERT INTO amounts VALUES (1,1.50),(2,2.25),(3,NULL),(4,-12.30),(5,1.50)",
    );
    assert_eq!(
        query_scalar(
            &mut s,
            "SELECT GROUP_CONCAT(amount) FROM amounts WHERE id <= 2"
        ),
        "1.50,2.25",
    );
    assert_eq!(
        query_rows(
            &mut s,
            "SELECT GROUP_CONCAT(amount ORDER BY id DESC SEPARATOR '|'), \
             GROUP_CONCAT(DISTINCT amount ORDER BY amount) FROM amounts",
        ),
        vec![vec![
            Some(String::from("1.50|-12.30|2.25|1.50")),
            Some(String::from("-12.30,1.50,2.25"))
        ]],
    );
    assert_eq!(
        query_rows(
            &mut s,
            "SELECT GROUP_CONCAT(amount) FROM amounts WHERE id = 3"
        ),
        vec![vec![None]],
    );
}
