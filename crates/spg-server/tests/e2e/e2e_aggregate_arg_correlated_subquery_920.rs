//! 9.2.0 — a subquery of a grouped statement reads the outer grouping key
//! where it names it, and its own columns everywhere else. Grouped by `x`,
//! `sum((SELECT count(*) FROM wu WHERE wu.x = wt.x))` compared `wu.x` with
//! itself, as did `WHERE x = wt.x` in a subquery of the select list, HAVING
//! or ORDER BY: both tables have an `x`. Expected values are PostgreSQL
//! 18.6's and MySQL 9.7.4's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok, query_rows, spawn};
use crate::e2e_table_locks_920::{ok, unique_dir};

const TABLES: [&str; 6] = [
    "CREATE TABLE wt (x int, v int)",
    "CREATE TABLE wu (x int, w int)",
    "CREATE TABLE wz (k int)",
    "INSERT INTO wt VALUES (1, 10), (2, 20), (2, 30)",
    "INSERT INTO wu VALUES (1, 1), (2, 2), (2, 3), (2, 4)",
    "INSERT INTO wz VALUES (1), (2)",
];

const PER_ROW: &str = "(SELECT count(*) FROM wu WHERE wu.x = wt.x)";

/// `(statement, answer)` both databases give; `{}` is `PER_ROW`.
const BOTH: [(&str, &str); 24] = [
    // in an aggregate's argument, the subquery reads the input row
    ("SELECT x, sum({}) FROM wt GROUP BY x ORDER BY x", "1|1,2|6"),
    ("SELECT x, max({}) FROM wt GROUP BY x ORDER BY x", "1|1,2|3"),
    ("SELECT sum({}) FROM wt", "7"),
    ("SELECT max({}) FROM wt", "3"),
    (
        "SELECT x, sum((SELECT sum(w) FROM wu WHERE wu.x = wt.x)) FROM wt GROUP BY wt.x \
         ORDER BY x",
        "1|1,2|18",
    ),
    (
        "SELECT o.x, sum((SELECT count(*) FROM wu WHERE wu.x = o.x)) FROM wt o GROUP BY o.x \
         ORDER BY o.x",
        "1|1,2|6",
    ),
    (
        "SELECT wt.x, sum({}) FROM wt JOIN wz ON wz.k = wt.x GROUP BY wt.x ORDER BY wt.x",
        "1|1,2|6",
    ),
    (
        "SELECT x, count(CASE WHEN EXISTS (SELECT 1 FROM wu WHERE wu.x = wt.x AND wu.w > 2) \
         THEN 1 END) FROM wt GROUP BY x ORDER BY x",
        "1|0,2|2",
    ),
    (
        "SELECT x, sum(v) FROM wt GROUP BY x HAVING sum({}) > 2",
        "2|50",
    ),
    ("SELECT x FROM wt GROUP BY x ORDER BY sum({}) DESC", "2,1"),
    (
        "SELECT x, sum({} + v) + {} FROM wt GROUP BY x ORDER BY x",
        "1|12,2|59",
    ),
    // an aggregate written in a subquery but over the outer query's rows
    (
        "SELECT x, (SELECT sum(v + {})) FROM wt GROUP BY x ORDER BY x",
        "1|11,2|56",
    ),
    (
        "SELECT x, (SELECT sum(wz.k + {}) FROM wz) FROM wt GROUP BY x ORDER BY x",
        "1|5,2|9",
    ),
    // outside one it reads the group, and a bare name is its own column
    (
        "SELECT x, (SELECT count(*) FROM wu WHERE x = wt.x) FROM wt GROUP BY x ORDER BY x",
        "1|1,2|3",
    ),
    (
        "SELECT x FROM wt GROUP BY x HAVING (SELECT count(*) FROM wu WHERE x = wt.x) > 1",
        "2",
    ),
    (
        "SELECT x FROM wt GROUP BY x ORDER BY (SELECT count(*) FROM wu WHERE x = wt.x) DESC",
        "2,1",
    ),
    (
        "SELECT x, (SELECT count(*) FROM wu WHERE x = 1 AND wt.x > 0) FROM wt GROUP BY x \
         ORDER BY x",
        "1|1,2|1",
    ),
    (
        "SELECT x, (SELECT count(*) FROM wu wt WHERE wt.x = 2) FROM wt GROUP BY x ORDER BY x",
        "1|3,2|3",
    ),
    (
        "SELECT x, (SELECT count(*) FROM wu WHERE w = x AND wt.x > 0) FROM wt GROUP BY x \
         ORDER BY x",
        "1|2,2|2",
    ),
    (
        "SELECT x, (SELECT max(k) FROM wz WHERE k = x) FROM wt GROUP BY x ORDER BY x",
        "1|1,2|2",
    ),
    (
        "SELECT k, (SELECT count(*) FROM wu WHERE w = k) FROM wt JOIN wz ON k = wt.x \
         GROUP BY k ORDER BY k",
        "1|1,2|1",
    ),
    (
        "SELECT x, (SELECT count(*) FROM wu LEFT JOIN wz ON x = wt.x AND k = w) FROM wt \
         GROUP BY x ORDER BY x",
        "1|4,2|4",
    ),
    (
        "SELECT x, (SELECT max((SELECT min(w) FROM wu WHERE x = wt.x AND w >= k)) FROM wz) \
         FROM wt GROUP BY x ORDER BY x",
        "1|1,2|2",
    ),
    (
        "SELECT x, (SELECT y.x FROM (SELECT wt.x) y) FROM wt GROUP BY x ORDER BY 1",
        "1|1,2|2",
    ),
];

const PG_TABLES: [&str; 3] = [
    "CREATE VIEW wvu AS SELECT x, w FROM wu",
    "CREATE TABLE wp (id int PRIMARY KEY, n int)",
    "INSERT INTO wp VALUES (1, 5), (2, 6)",
];

const PG: [(&str, &str); 16] = [
    (
        "SELECT x, sum(v) FILTER (WHERE {} > 1) FROM wt GROUP BY x ORDER BY x",
        "1|NULL,2|50",
    ),
    ("SELECT sum(v) FILTER (WHERE {} > 1) FROM wt", "50"),
    (
        "SELECT x, sum({}) FILTER (WHERE v > 20) FROM wt GROUP BY x ORDER BY x",
        "1|NULL,2|3",
    ),
    (
        "SELECT x, array_agg(v ORDER BY (SELECT count(*) FROM wu WHERE wu.x = wt.x \
         AND wu.w > wt.v / 10), v DESC) FROM wt GROUP BY x ORDER BY x",
        "1|{10},2|{30,20}",
    ),
    (
        "SELECT string_agg(v::text, ';' ORDER BY {} DESC, v) FROM wt",
        "20;30;10",
    ),
    (
        "SELECT x, percentile_cont(0.5) WITHIN GROUP (ORDER BY {}) FROM wt GROUP BY x \
         ORDER BY x",
        "1|1,2|3",
    ),
    (
        "SELECT x, v % 20, sum({}) FROM wt GROUP BY GROUPING SETS ((x), (v % 20), ()) \
         ORDER BY 1, 2, 3",
        "1|NULL|1,2|NULL|6,NULL|0|3,NULL|10|4,NULL|NULL|7",
    ),
    (
        "SELECT x, sum(sum({})) OVER (ORDER BY x) FROM wt GROUP BY x ORDER BY x",
        "1|1,2|7",
    ),
    (
        "SELECT x, array_agg(ARRAY(SELECT w FROM wu WHERE wu.x = wt.x ORDER BY w)) FROM wt \
         GROUP BY x ORDER BY x",
        "1|{{1}},2|{{2,3,4},{2,3,4}}",
    ),
    (
        "SELECT x, (SELECT count(*) FROM generate_series(1, x) x) FROM wt GROUP BY x ORDER BY x",
        "1|1,2|2",
    ),
    (
        "SELECT x, (SELECT count(*) FROM generate_series(1, 5) x WHERE x <= wt.x) FROM wt \
         GROUP BY x ORDER BY x",
        "1|1,2|2",
    ),
    (
        "SELECT x, (SELECT count(*) FROM (VALUES (1), (2)) q(x) WHERE x = wt.x) FROM wt \
         GROUP BY x ORDER BY x",
        "1|1,2|1",
    ),
    (
        "SELECT x, (SELECT count(*) FROM wu CROSS JOIN LATERAL (SELECT wu.w WHERE x = wt.x) q) \
         FROM wt GROUP BY x ORDER BY x",
        "1|1,2|3",
    ),
    (
        "SELECT x, (SELECT count(*) FROM wvu WHERE x = wt.x) FROM wt GROUP BY x ORDER BY x",
        "1|1,2|3",
    ),
    // a column the grouped primary key determines
    (
        "SELECT id, (SELECT count(*) FROM wu WHERE x = wp.n - 4) FROM wp GROUP BY wp.id \
         ORDER BY id",
        "1|1,2|3",
    ),
    (
        "SELECT id, (SELECT count(*) FROM wu WHERE x = n - 4) FROM wp GROUP BY id ORDER BY id",
        "1|1,2|3",
    ),
];

#[test]
fn a_subquery_of_a_grouped_statement_reads_the_key_it_names() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in TABLES.iter().chain(&PG_TABLES) {
        ok(&mut s, sql);
    }
    let mut wrong = Vec::new();
    for (sql, want) in BOTH.iter().chain(&PG) {
        let sql = sql.replace("{}", PER_ROW);
        let got = one(&mut s, &sql);
        if got != *want {
            wrong.push(format!("{sql}\n  want {want}\n  got  {got}"));
        }
    }
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn over_the_mysql_protocol_too() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "keys");
    for sql in TABLES {
        exec_ok(&mut s, sql);
    }
    let mut wrong = Vec::new();
    for (sql, want) in BOTH {
        let sql = sql.replace("{}", PER_ROW);
        let rows: Vec<String> = query_rows(&mut s, &sql)
            .into_iter()
            .map(|r| r.into_iter().flatten().collect::<Vec<_>>().join("|"))
            .collect();
        let got = rows.join(",");
        if got != want {
            wrong.push(format!("{sql}\n  want {want}\n  got  {got}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
