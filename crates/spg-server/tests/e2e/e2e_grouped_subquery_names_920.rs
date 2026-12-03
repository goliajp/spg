//! 9.2.0 — which column a name in a subquery of a grouped statement is: the
//! nearest FROM that supplies it, over views, WITH queries, derived tables and
//! the items beside them, and the outer grouping key only where none does.
//! Expected values are PostgreSQL 18.6's and MySQL 9.7.4's.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_mysqlwire_query::{
    auth_open_mode_with_db, column_names, err_parts, exec_ok, read_packet, read_rows, send_query,
    spawn,
};
use crate::e2e_table_locks_920::{ok, unique_dir};

const TABLES: [&str; 9] = [
    "CREATE TABLE wt (x int, v int)",
    "CREATE TABLE wu (x int, w int)",
    "CREATE TABLE wz (k int)",
    "INSERT INTO wt VALUES (1, 10), (2, 20), (2, 30)",
    "INSERT INTO wu VALUES (1, 1), (2, 2), (2, 3), (2, 4)",
    "INSERT INTO wz VALUES (1), (2)",
    "CREATE VIEW wvz AS SELECT k FROM wz WHERE k = 1",
    "CREATE TABLE wp (id int PRIMARY KEY, n int)",
    "INSERT INTO wp VALUES (1, 5), (2, 6)",
];

const MYSQL_TABLES: [&str; 4] = [
    "CREATE TABLE ct (`userId` int, v int)",
    "CREATE TABLE cu (`userId` int, w int)",
    "INSERT INTO ct VALUES (1, 10), (2, 20), (2, 30)",
    "INSERT INTO cu VALUES (1, 1), (2, 2), (2, 3), (2, 4)",
];

/// `(statement, answer)` both databases give.
const BOTH: [(&str, &str); 18] = [
    // a column beside an item whose columns cannot be listed
    (
        "SELECT x, (SELECT count(*) FROM wu JOIN wvz ON true WHERE x = wt.x) AS c FROM wt \
         GROUP BY x ORDER BY x",
        "1|1,2|3",
    ),
    (
        "SELECT x, (SELECT count(*) FROM wu, (SELECT max(k) FROM wz) m WHERE x = wt.x) AS c \
         FROM wt GROUP BY x ORDER BY x",
        "1|1,2|3",
    ),
    (
        "SELECT x FROM wt GROUP BY x HAVING (SELECT count(*) FROM wu, (SELECT max(k) FROM wz) \
         m WHERE x = wt.x) > 1",
        "2",
    ),
    (
        "SELECT x, (SELECT count(*) FROM (SELECT wu.* FROM wu, (SELECT max(k) FROM wz) m) b \
         WHERE x = wt.x) AS c FROM wt GROUP BY x ORDER BY x",
        "1|1,2|3",
    ),
    // a WITH query of a statement around the one that names it
    (
        "SELECT x, (WITH c AS (SELECT x FROM wu), d AS (SELECT count(*) n FROM c WHERE x = \
         wt.x) SELECT n FROM d) AS c FROM wt GROUP BY x ORDER BY x",
        "1|1,2|3",
    ),
    (
        "SELECT x, (WITH c AS (SELECT x FROM wu) SELECT q.n FROM (SELECT count(*) n FROM c \
         WHERE x = wt.x) q) AS c FROM wt GROUP BY x ORDER BY x",
        "1|1,2|3",
    ),
    (
        "SELECT x, (WITH c AS (SELECT x FROM wu) SELECT (SELECT count(*) FROM c WHERE x = \
         wt.x)) AS c FROM wt GROUP BY x ORDER BY x",
        "1|1,2|3",
    ),
    (
        "SELECT x, (WITH c AS (SELECT x FROM wu) SELECT count(*) FROM wz WHERE k = 0 UNION \
         SELECT count(*) FROM c WHERE x = wt.x ORDER BY 1 DESC LIMIT 1) AS c FROM wt GROUP BY \
         x ORDER BY x",
        "1|1,2|3",
    ),
    (
        "SELECT x, (WITH wu AS (SELECT k FROM wz) SELECT q.n FROM (SELECT count(*) n FROM wu \
         WHERE k = x) q) AS c FROM wt GROUP BY x ORDER BY x",
        "1|1,2|1",
    ),
    // a derived table reads an outer statement, not the items beside it
    (
        "SELECT x, (SELECT sum(q.y) FROM wu, (SELECT x AS y) q) AS c FROM wt GROUP BY x ORDER \
         BY x",
        "1|4,2|8",
    ),
    (
        "SELECT x, (SELECT sum(q.y) FROM wu, LATERAL (SELECT x AS y) q) AS c FROM wt GROUP BY \
         x ORDER BY x",
        "1|7,2|7",
    ),
    (
        "SELECT x, (SELECT sum(q.y) FROM wu, (SELECT x AS y) q WHERE wu.x = wt.x) AS c FROM \
         wt ORDER BY x",
        "1|1,2|6,2|6",
    ),
    (
        "SELECT x, (SELECT sum(q.n) FROM wu, (SELECT count(*) n FROM wz WHERE k <= x) q) AS c \
         FROM wt GROUP BY x ORDER BY x",
        "1|4,2|8",
    ),
    (
        "SELECT x, v FROM wt WHERE x IN (SELECT q.y FROM wu, (SELECT x AS y) q WHERE wu.x = \
         1) ORDER BY x, v",
        "1|10,2|20,2|30",
    ),
    // a sort key or a grouping key that is the outer row's is no position
    (
        "SELECT x, (SELECT w FROM wu ORDER BY wt.x, w DESC LIMIT 1) AS c FROM wt ORDER BY x",
        "1|4,2|4,2|4",
    ),
    (
        "SELECT x, (SELECT w FROM wu ORDER BY -wt.x, w DESC LIMIT 1) AS c FROM wt GROUP BY x \
         ORDER BY x",
        "1|4,2|4",
    ),
    (
        "SELECT x, (SELECT count(*) FROM (SELECT count(*) FROM wu GROUP BY wt.x) q) AS c FROM \
         wt GROUP BY x ORDER BY x",
        "1|1,2|1",
    ),
    // a column the grouped primary key determines, through a WITH query
    (
        "SELECT id, (WITH c AS (SELECT x FROM wu) SELECT q.n FROM (SELECT count(*) n FROM c \
         WHERE x = wp.n - 4) q) AS c FROM wp GROUP BY id ORDER BY id",
        "1|1,2|3",
    ),
];

const PG: [(&str, &str); 9] = [
    // an expression key read in a derived table keeps its output name
    (
        "SELECT abs(x), (SELECT y.abs FROM (SELECT abs(x)) y) FROM wt GROUP BY x, abs(x) \
         ORDER BY 1",
        "1|1,2|2",
    ),
    (
        "SELECT x, ARRAY(SELECT q.y FROM wu, (SELECT x AS y) q) FROM wt GROUP BY x ORDER BY x",
        "1|{1,1,1,1},2|{2,2,2,2}",
    ),
    (
        "SELECT x, (SELECT count(*) FROM (SELECT DISTINCT ON (wt.x) w FROM wu ORDER BY wt.x, \
         w) q) FROM wt GROUP BY x ORDER BY x",
        "1|1,2|1",
    ),
    (
        "SELECT x, (SELECT count(*) FROM (SELECT DISTINCT ON (wt.x) w FROM wu) q) FROM wt \
         ORDER BY x",
        "1|1,2|1,2|1",
    ),
    (
        "SELECT l.w FROM wt, LATERAL (SELECT DISTINCT ON (wt.x) w FROM wu ORDER BY wt.x, w) l",
        "1,1,1",
    ),
    (
        "SELECT l.w FROM wz, LATERAL (SELECT DISTINCT ON (x) w FROM wu WHERE w >= k ORDER BY \
         x, w) l ORDER BY 1",
        "1,2,2",
    ),
    // a qualifier is compared with its case
    (
        "SELECT x, (SELECT count(*) FROM wu \"WT\" WHERE \"WT\".x = wt.x) FROM wt GROUP BY x \
         ORDER BY x",
        "1|1,2|3",
    ),
    (
        "SELECT id, (SELECT count(*) FROM generate_series(1, n)) FROM wp GROUP BY id ORDER BY id",
        "1|5,2|6",
    ),
    (
        "SELECT x, (SELECT count(*) FROM (SELECT DISTINCT ON (w % (min(v) / 10)) w FROM wu) q) \
         FROM wt GROUP BY x ORDER BY x",
        "1|1,2|2",
    ),
];

const PG_ERRORS: [(&str, &str); 4] = [
    (
        "SELECT x, (WITH c AS (SELECT w FROM wu) SELECT q.n FROM (SELECT count(*) n FROM c \
         WHERE w = v) q) AS c FROM wt GROUP BY x ORDER BY x",
        "42803 subquery uses ungrouped column \"wt.v\" from outer query",
    ),
    (
        "SELECT x, (WITH d AS (SELECT count(*) c FROM wu WHERE w = v) SELECT c FROM d) AS c \
         FROM wt GROUP BY x ORDER BY x",
        "42803 subquery uses ungrouped column \"wt.v\" from outer query",
    ),
    (
        "SELECT x, (SELECT count(*) FROM generate_series(1, v)) AS c FROM wt GROUP BY x ORDER \
         BY x",
        "42803 subquery uses ungrouped column \"wt.v\" from outer query",
    ),
    (
        "SELECT x, (SELECT sum(q.y) FROM wu, (SELECT w AS y) q) AS c FROM wt GROUP BY x ORDER \
         BY x",
        "42703 column \"w\" does not exist",
    ),
];

const MYSQL: [(&str, &str); 11] = [
    // column names have no case, whichever way they are written
    (
        "SELECT userId, (SELECT count(*) FROM cu WHERE userId = ct.userId) c FROM ct GROUP BY \
         userId ORDER BY userId",
        "1|1,2|3",
    ),
    (
        "SELECT `userId`, (SELECT count(*) FROM cu WHERE userId = ct.userId) c FROM ct GROUP \
         BY `userId` ORDER BY 1",
        "1|1,2|3",
    ),
    (
        "SELECT userId, (SELECT count(*) FROM cu WHERE `userId` = ct.`userId`) c FROM ct \
         GROUP BY userId ORDER BY 1",
        "1|1,2|3",
    ),
    (
        "SELECT v, (SELECT count(*) FROM cu WHERE userId = ct.USERID) c FROM ct ORDER BY v",
        "10|1,20|3,30|3",
    ),
    (
        "SELECT USERID, count(*) c FROM ct GROUP BY `userId` ORDER BY 1",
        "1|1,2|2",
    ),
    (
        "SELECT userId, (SELECT count(*) FROM (SELECT `userId` FROM cu) q WHERE userId = \
         ct.userId) c FROM ct GROUP BY userId ORDER BY userId",
        "1|1,2|3",
    ),
    (
        "SELECT `userId`, sum(V) FROM ct GROUP BY USERID HAVING USERID > 1",
        "2|50",
    ),
    // HAVING reads an output name before an outer column
    (
        "SELECT x, (SELECT count(*) AS x FROM wz HAVING x > 1) c FROM wt GROUP BY x ORDER BY x",
        "1|2,2|2",
    ),
    (
        "SELECT x, (SELECT count(*) AS n FROM wz HAVING n > x) c FROM wt GROUP BY x ORDER BY x",
        "1|2,2|NULL",
    ),
    (
        "SELECT x, (SELECT count(*) AS x FROM wz HAVING x + wt.x > 3) c FROM wt GROUP BY x \
         ORDER BY x",
        "1|NULL,2|2",
    ),
    // an expression key read in a derived table keeps its output name
    (
        "SELECT x, (SELECT y.`abs(x)` FROM (SELECT abs(x)) y) c FROM wt GROUP BY x, abs(x) \
         ORDER BY 1",
        "1|1,2|2",
    ),
];

fn wrong(got: String, (sql, want): &(&str, &str)) -> Option<String> {
    (got != *want).then(|| format!("{sql}\n  want {want}\n  got  {got}"))
}

#[test]
fn a_name_is_the_nearest_column_in_a_grouped_statements_subquery() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in TABLES {
        ok(&mut s, sql);
    }
    let mut bad: Vec<String> = Vec::new();
    for case in BOTH.iter().chain(&PG) {
        bad.extend(wrong(one(&mut s, case.0), case));
    }
    for case in &PG_ERRORS {
        let got = err(&mut s, case.0);
        let first = got.lines().next().unwrap_or_default().to_string();
        bad.extend(wrong(first, case));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn and_over_the_mysql_protocol() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "names");
    for sql in TABLES.iter().chain(&MYSQL_TABLES) {
        exec_ok(&mut s, sql);
    }
    let mut bad: Vec<String> = Vec::new();
    for case in BOTH.iter().chain(&MYSQL) {
        let shown = |v: Option<String>| v.unwrap_or_else(|| "NULL".into());
        send_query(&mut s, case.0);
        let (_seq, first) = read_packet(&mut s);
        if first[0] == 0xff {
            bad.extend(wrong(format!("{:?}", err_parts(&first)), case));
            continue;
        }
        let rows: Vec<String> = read_rows(&mut s, &first)
            .into_iter()
            .map(|r| r.into_iter().map(shown).collect::<Vec<_>>().join("|"))
            .collect();
        bad.extend(wrong(rows.join(","), case));
    }
    // a respelt column is still named as it was written
    let sql = "SELECT ct.USERID, ct.V+1 FROM ct GROUP BY `userId`, v";
    bad.extend(wrong(
        column_names(&mut s, sql).join(","),
        &(sql, "USERID,ct.V+1"),
    ));
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
