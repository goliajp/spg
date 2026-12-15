//! Which relation a name is of when a MySQL CREATE TABLE … SELECT reads it
//! through derived tables: a WITH query around it, the session's temporary
//! table, or one of the database it is written with, as in MySQL 9.7.4.

use crate::e2e_mysql_ctas_derived_920::open;
use crate::e2e_mysql_ctas_union_920::check;
use crate::e2e_mysqlwire_query::{err_of, exec_ok, query_rows};

/// The SELECT and each column SHOW CREATE TABLE writes.
const WITH_QUERIES: &[(&str, &[&str])] = &[
    (
        "SELECT * FROM (WITH tn AS (SELECT 'a' z) SELECT * FROM (SELECT * FROM tn) i) x",
        &["`z` varchar(1) NOT NULL DEFAULT ''"],
    ),
    (
        "SELECT * FROM (WITH tn AS (SELECT 'a' k, 'b' d) SELECT * FROM (SELECT * FROM (SELECT * FROM tn) j) i) x",
        &[
            "`k` varchar(1) NOT NULL DEFAULT ''",
            "`d` varchar(1) NOT NULL DEFAULT ''",
        ],
    ),
    (
        "SELECT * FROM (WITH tn AS (SELECT 'a' z) SELECT * FROM (SELECT tz.*, w.* FROM tn w JOIN tz ON 1) i) x",
        &["`k` int DEFAULT NULL", "`z` varchar(1) NOT NULL DEFAULT ''"],
    ),
    (
        "SELECT * FROM (WITH tn (d, k) AS (SELECT regexp_substr(v,'b'), v FROM t) SELECT * FROM (SELECT * FROM tn) i) x",
        &["`d` varchar(9) DEFAULT NULL", "`k` varchar(9) DEFAULT NULL"],
    ),
    (
        "SELECT v FROM (WITH t AS (SELECT l v FROM t UNION ALL SELECT vn FROM ty) SELECT v FROM t) x",
        &["`v` varchar(20) DEFAULT NULL"],
    ),
    (
        "SELECT a, n FROM (WITH RECURSIVE c AS (SELECT v a, 1 n FROM t UNION ALL SELECT a, n + 1 FROM c WHERE n < 2) SELECT a, n FROM c) x",
        &["`a` varchar(9) DEFAULT NULL", "`n` bigint DEFAULT NULL"],
    ),
    (
        "SELECT nu FROM (WITH RECURSIVE c AS (SELECT 1 n UNION ALL SELECT n + 1 FROM c WHERE n < 2) SELECT t.nu FROM t, c) x",
        &["`nu` int unsigned DEFAULT NULL"],
    ),
    (
        "SELECT a FROM (WITH c AS (SELECT v a FROM t), e AS (SELECT a FROM c UNION ALL SELECT l FROM t) SELECT a FROM e) x",
        &["`a` varchar(20) DEFAULT NULL"],
    ),
    (
        "SELECT d + 1 d FROM (WITH tn AS (SELECT n d FROM t UNION ALL SELECT NULL) SELECT d FROM tn) x",
        &["`d` bigint DEFAULT NULL"],
    ),
];

/// A grouping with ROLLUP in a join, and beside and inside a parenthesised
/// one.
const ROLLUPS: &[(&str, &[&str])] = &[
    (
        "SELECT d.* FROM tz LEFT JOIN (tnn JOIN ty ON ty.id = 1) ON tz.k = 12 JOIN (SELECT v, count(*) c FROM t GROUP BY v WITH ROLLUP) d ON 1",
        &[
            "`v` varchar(9) DEFAULT NULL",
            "`c` bigint NOT NULL DEFAULT '0'",
        ],
    ),
    (
        "SELECT tz.k, v, c FROM tz LEFT JOIN (tn JOIN (SELECT v, count(*) c FROM t GROUP BY v WITH ROLLUP) d ON 1) ON tz.k = 12",
        &[
            "`k` int DEFAULT NULL",
            "`v` varchar(9) DEFAULT NULL",
            "`c` bigint DEFAULT '0'",
        ],
    ),
    (
        "SELECT * FROM tnn LEFT JOIN (tz JOIN (SELECT v, count(*) c FROM t GROUP BY v WITH ROLLUP) d ON 1) ON 1",
        &[
            "`nvb` varbinary(9) NOT NULL",
            "`k` int DEFAULT NULL",
            "`v` varchar(9) DEFAULT NULL",
            "`c` bigint DEFAULT '0'",
        ],
    ),
    (
        "SELECT * FROM (SELECT v, count(*) c FROM t GROUP BY v WITH ROLLUP) d JOIN tz ON 1",
        &[
            "`v` varchar(9) DEFAULT NULL",
            "`c` bigint NOT NULL DEFAULT '0'",
            "`k` int DEFAULT NULL",
        ],
    ),
];

const FAR: &[&str] = &[
    "CREATE TABLE same (a varchar(5), b int NOT NULL)",
    "INSERT INTO same VALUES ('here', 1)",
    "CREATE TABLE other (a varchar(6))",
    "CREATE DATABASE ctas_far",
    "CREATE TABLE ctas_far.same (a varchar(15), b bigint unsigned)",
    "INSERT INTO ctas_far.same VALUES ('there there', 2)",
    "CREATE VIEW ctas_far.other AS SELECT a, b FROM ctas_far.same",
];

const DATABASES: &[(&str, &[&str])] = &[
    (
        "SELECT a, b FROM (SELECT a, b FROM ctas_far.same) d",
        &[
            "`a` varchar(15) DEFAULT NULL",
            "`b` bigint unsigned DEFAULT NULL",
        ],
    ),
    (
        "SELECT * FROM (SELECT * FROM same) d",
        &["`a` varchar(5) DEFAULT NULL", "`b` int NOT NULL"],
    ),
    (
        "SELECT * FROM (SELECT * FROM ctas_far.other) d",
        &[
            "`a` varchar(15) DEFAULT NULL",
            "`b` bigint unsigned DEFAULT NULL",
        ],
    ),
    (
        "SELECT a, b FROM (SELECT a, b FROM ctas_far.other) d",
        &[
            "`a` varchar(15) DEFAULT NULL",
            "`b` bigint unsigned DEFAULT NULL",
        ],
    ),
    (
        "SELECT a FROM ctas_far.other",
        &["`a` varchar(15) DEFAULT NULL"],
    ),
    (
        "SELECT regexp_substr(a,'e') r FROM (SELECT a FROM ctas_far.same) d",
        &["`r` varchar(15) DEFAULT NULL"],
    ),
    (
        "SELECT a FROM (SELECT a FROM same UNION ALL SELECT a FROM ctas_far.same) d",
        &["`a` varchar(15) DEFAULT NULL"],
    ),
];

const SHADOWED: &[&str] = &[
    "CREATE TABLE shadowed (a varchar(8), b smallint)",
    "INSERT INTO shadowed VALUES ('stored', 1)",
    "CREATE TEMPORARY TABLE shadowed (a varchar(11), b int unsigned, x binary(3))",
    "INSERT INTO shadowed VALUES ('own', 2, 't')",
];

const TEMPORARY: &[(&str, &[&str])] = &[
    (
        "SELECT * FROM (SELECT * FROM shadowed) d",
        &[
            "`a` varchar(11) DEFAULT NULL",
            "`b` int unsigned DEFAULT NULL",
            "`x` binary(3) DEFAULT NULL",
        ],
    ),
    (
        "SELECT a, r FROM (SELECT a, regexp_substr(a,'o') r FROM shadowed) d",
        &[
            "`a` varchar(11) DEFAULT NULL",
            "`r` varchar(11) DEFAULT NULL",
        ],
    ),
];

#[test]
fn a_with_query_hides_a_table_of_its_name() {
    let (_guard, mut s) = open("ctas_with");
    check(&mut s, WITH_QUERIES);
    exec_ok(&mut s, &format!("CREATE VIEW w AS {}", WITH_QUERIES[0].0));
    for table in ["x0", "w"] {
        let held = query_rows(&mut s, &format!("SELECT z FROM {table}"));
        assert_eq!(held, [[Some("a".to_string())]], "{table}");
    }
}

#[test]
fn a_rollup_in_a_join_gives_a_star_its_own_columns() {
    let (_guard, mut s) = open("ctas_rollup_join");
    check(&mut s, ROLLUPS);
}

/// MySQL takes no second bare `*`.
#[test]
fn a_second_star_over_a_merged_join_is_refused() {
    let (_guard, mut s) = open("ctas_two_stars");
    for sql in [
        "CREATE TABLE a AS SELECT *, * FROM tn JOIN tz USING (k)",
        "CREATE TABLE a AS SELECT * FROM (SELECT *, * FROM tn NATURAL JOIN tz) d",
    ] {
        let (code, _, message) = err_of(&mut s, sql);
        assert_eq!(
            (code, message.as_str()),
            (1060, "Duplicate column name 'k'")
        );
    }
    assert_eq!(err_of(&mut s, "SELECT * FROM a").0, 1146);
}

/// A table, and a view, of another database beside ones of the same names.
#[test]
fn a_name_written_with_its_database_is_of_that_one() {
    let (_guard, mut s) = open("ctas_near");
    for sql in FAR {
        exec_ok(&mut s, sql);
    }
    check(&mut s, DATABASES);
    let held = query_rows(&mut s, "SELECT a FROM x3");
    assert_eq!(held, [[Some("there there".to_string())]]);
}

#[test]
fn a_temporary_table_is_read_before_the_stored_one_it_hides() {
    let (_guard, mut s) = open("ctas_temporary");
    for sql in SHADOWED {
        exec_ok(&mut s, sql);
    }
    check(&mut s, TEMPORARY);
    let held = query_rows(&mut s, "SELECT a FROM x0");
    assert_eq!(held, [[Some("own".to_string())]]);
}
