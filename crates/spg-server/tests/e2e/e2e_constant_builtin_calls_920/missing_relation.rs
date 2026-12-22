//! A relation missing from a query level's own WITH or FROM is refused
//! before the operands of that level's expressions; one named anywhere
//! else is not. Every statement was run on PostgreSQL 18.6; its answers are
//! the expectations.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

const GONE: (&str, &str) = ("42P01", "relation \"nosuch\" does not exist");
const LENGTH: (&str, &str) = ("42883", "function length(integer) does not exist");
const COLLATE: (&str, &str) = ("42804", "collations are not supported by type integer");

fn all_refused(cases: &[(&str, (&str, &str))]) {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "CREATE TABLE ej (x text, n int)");
    ok(&mut s, "CREATE TABLE ck (k int PRIMARY KEY, n int)");
    ok(&mut s, "CREATE VIEW v AS SELECT x FROM ej");
    let mut wrong = Vec::new();
    for (sql, expected) in cases {
        let (code, message, _) = refused(&mut s, sql);
        if (code.as_str(), message.as_str()) != *expected {
            wrong.push(format!("{sql}: {code} {message}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_missing_relation_of_the_level_is_refused_first() {
    all_refused(&[
        "SELECT length(1) FROM nosuch",
        "SELECT upper(now()), a FROM nosuch WHERE a > 1",
        "SELECT n COLLATE \"C\" FROM nosuch",
        "SELECT length(1) FROM ej JOIN nosuch ON true",
        "SELECT n COLLATE \"C\" FROM ej JOIN nosuch ON true",
        "SELECT length(1) FROM ej JOIN ej e2 ON EXISTS (SELECT 1 FROM nosuch)",
        "SELECT length(1) FROM (SELECT 1 FROM nosuch) d",
        "SELECT length(1) FROM (SELECT 1 FROM ej WHERE EXISTS (SELECT 1 FROM nosuch)) d",
        "SELECT x FROM ej WHERE EXISTS (SELECT length(1) FROM nosuch)",
        "SELECT x FROM ej WHERE EXISTS (SELECT n COLLATE \"C\" FROM nosuch)",
        "SELECT x FROM ej WHERE EXISTS (SELECT length(1) FROM (SELECT 1 FROM nosuch) d)",
        "SELECT x FROM ej WHERE EXISTS (SELECT 1 FROM ej WHERE EXISTS (SELECT length(1) FROM nosuch))",
        "SELECT (SELECT length(1) FROM nosuch)",
        "SELECT (SELECT length(1) FROM nosuch) FROM ej",
        "SELECT 1 UNION ALL SELECT length(1) FROM nosuch",
        "WITH q AS (SELECT 1 FROM nosuch) SELECT length(1) FROM ej",
        "WITH q AS (SELECT 1 FROM nosuch) SELECT length(1) FROM q",
        "WITH q AS (SELECT 1 AS a) SELECT 1 FROM ej WHERE EXISTS (SELECT length(1) FROM q JOIN nosuch ON true)",
        "INSERT INTO ej (n) SELECT length(1) FROM nosuch",
    ]
    .map(|sql| (sql, GONE)));
}

#[test]
fn a_relation_missing_elsewhere_is_not() {
    let concat = ("42883", "operator does not exist: text || integer[]");
    let abs = ("42883", "function abs(text) does not exist");
    all_refused(&[
        (
            "SELECT n COLLATE \"C\" FROM ej WHERE EXISTS (SELECT 1 FROM nosuch)",
            COLLATE,
        ),
        (
            "SELECT n COLLATE \"C\" FROM ej UNION ALL SELECT 'a' FROM nosuch",
            COLLATE,
        ),
        (
            "SELECT n COLLATE \"C\", (SELECT 1 FROM nosuch) FROM ej",
            COLLATE,
        ),
        (
            "SELECT x || ARRAY[1] FROM ej WHERE n IN (SELECT 1 FROM nosuch)",
            concat,
        ),
        (
            "SELECT abs(x) FROM ej WHERE EXISTS (SELECT 1 FROM nosuch)",
            abs,
        ),
        (
            "SELECT length(1) FROM ej WHERE EXISTS (SELECT 1 FROM nosuch)",
            LENGTH,
        ),
        (
            "SELECT length(1) FROM ej ORDER BY (SELECT 1 FROM nosuch)",
            LENGTH,
        ),
        ("SELECT length(1) UNION ALL SELECT 1 FROM nosuch", LENGTH),
        ("SELECT length(1), (SELECT 1 FROM nosuch)", LENGTH),
        (
            "SELECT x FROM ej WHERE EXISTS (SELECT length(1) FROM ej WHERE EXISTS (SELECT 1 FROM nosuch))",
            LENGTH,
        ),
        ("WITH q AS (SELECT length(1)) SELECT * FROM nosuch", LENGTH),
    ]);
}

#[test]
fn a_relation_that_exists_is_found() {
    all_refused(&[
        "WITH q AS (SELECT 1 AS a) SELECT length(1) FROM q",
        "WITH q AS (SELECT 1 AS a) SELECT (SELECT length(1) FROM q)",
        "WITH q AS (SELECT 1 AS a) SELECT 1 FROM ej WHERE EXISTS (SELECT length(1) FROM q)",
        "SELECT 1 FROM ej WHERE EXISTS (WITH q AS (SELECT 1 AS a) SELECT length(1) FROM q)",
        "WITH q AS (SELECT 1 AS a), r AS (SELECT length(1) FROM q) SELECT * FROM r",
        "WITH RECURSIVE q AS (SELECT 1 AS a UNION ALL SELECT length(1) FROM q WHERE a < 3) SELECT * FROM q",
        "WITH q AS (SELECT 1 AS a) SELECT * FROM (SELECT length(1) FROM q) d",
        "WITH q AS (SELECT 1 AS a) SELECT 1 FROM q UNION ALL SELECT length(1) FROM q",
        "SELECT length(1) FROM v",
        "SELECT length(1) FROM pg_class",
        "SELECT length(1) FROM pg_stat_activity",
        "SELECT length(1) FROM information_schema.tables",
        "SELECT length(1) FROM generate_series(1, 2) g",
        "SELECT length(1) FROM ej, LATERAL (SELECT x) l",
        "WITH q AS (SELECT 1 AS a) INSERT INTO ej (n) SELECT length(1) FROM q",
    ]
    .map(|sql| (sql, LENGTH)));
}

#[test]
fn a_refused_join_condition_comes_before_a_later_join() {
    all_refused(&[
        (
            "SELECT 1 FROM ej JOIN ej e2 ON length(1) = 1 JOIN nosuch ON true",
            LENGTH,
        ),
        (
            "SELECT length(1) FROM ej JOIN ej e2 ON length(1) = 1 JOIN nosuch ON true",
            LENGTH,
        ),
        (
            "SELECT 1 FROM ej JOIN ej e2 ON (e2.n COLLATE \"C\") = 'a' JOIN nosuch ON true",
            COLLATE,
        ),
        (
            "SELECT x FROM ej WHERE EXISTS (SELECT 1 FROM ej a JOIN ej e2 ON length(1) = 1 JOIN nosuch ON true)",
            LENGTH,
        ),
        (
            "SELECT 1 FROM ej JOIN ej e2 ON length(1) = 1 AND EXISTS (SELECT 1 FROM nosuch)",
            LENGTH,
        ),
        (
            "SELECT x FROM ej WHERE EXISTS (SELECT 1 FROM ej a JOIN ej b ON length(1) = 1 JOIN ej c ON EXISTS (SELECT 1 FROM nosuch))",
            LENGTH,
        ),
        (
            "SELECT upper(1) FROM ej JOIN ej e2 ON EXISTS (SELECT 1 FROM nosuch) JOIN ej e3 ON length(1) = 1",
            GONE,
        ),
        ("SELECT 1 FROM ej JOIN nosuch ON length(1) = 1", GONE),
    ]);
}

#[test]
fn a_nested_level_over_known_columns_looks_up_its_relations_too() {
    all_refused(&[
        "SELECT x FROM ej WHERE EXISTS (SELECT length(1) FROM ej a JOIN ej b ON EXISTS (SELECT 1 FROM nosuch))",
        "SELECT x FROM ej WHERE EXISTS (WITH q AS (SELECT 1 FROM nosuch) SELECT length(1) FROM ej)",
        "SELECT * FROM (SELECT length(1) FROM ej a JOIN ej b ON EXISTS (SELECT 1 FROM nosuch)) d",
        "SELECT x FROM ej WHERE EXISTS (SELECT length(1) FROM (SELECT 1 AS a FROM ej WHERE EXISTS (SELECT 1 FROM nosuch)) d)",
        "UPDATE ej SET n = (SELECT length(1) FROM ej a JOIN ej b ON EXISTS (SELECT 1 FROM nosuch))",
    ]
    .map(|sql| (sql, GONE)));
    all_refused(&[
        "SELECT x FROM ej WHERE EXISTS (SELECT length(1) FROM ej a WHERE EXISTS (SELECT 1 FROM nosuch))",
        "SELECT * FROM (SELECT length(1) FROM ej WHERE EXISTS (SELECT 1 FROM nosuch)) d",
        "WITH q AS (SELECT 1 AS a) SELECT * FROM (SELECT length(1) FROM ej JOIN q ON true) d",
        "WITH q AS (SELECT 1 AS a) SELECT 1 FROM ej WHERE EXISTS (SELECT length(1) FROM ej a JOIN ej b ON EXISTS (SELECT 1 FROM q))",
        "WITH q AS (SELECT 1 AS a) UPDATE ej SET n = (SELECT length(1) FROM ej JOIN q ON true)",
    ]
    .map(|sql| (sql, LENGTH)));
}

#[test]
fn a_recursive_with_names_the_queries_after_it() {
    all_refused(&[
        "WITH RECURSIVE q AS (SELECT length(1) FROM r), r AS (SELECT 1 AS a) SELECT * FROM q",
        "WITH RECURSIVE q AS (SELECT length(1) FROM ej a JOIN ej b ON EXISTS (SELECT 1 FROM r)), r AS (SELECT 1 AS a) SELECT * FROM q",
        "WITH RECURSIVE q AS (SELECT 1 FROM r), r AS (SELECT 1 AS a) SELECT length(1) FROM q",
    ]
    .map(|sql| (sql, LENGTH)));
}

#[test]
fn a_missing_relation_of_a_dml_level_is_refused_first() {
    all_refused(&[
        "UPDATE ej SET n = length(1) FROM nosuch",
        "UPDATE ej SET n = length(1) FROM ej e2 JOIN nosuch ON true",
        "UPDATE ej SET n = length(1) FROM (SELECT 1 FROM nosuch) d",
        "UPDATE ej SET n = 1 FROM nosuch WHERE length(1) = 1",
        "UPDATE ej SET n = 1 FROM nosuch RETURNING length(1)",
        "UPDATE ej SET n = (SELECT length(1) FROM nosuch)",
        "UPDATE ej SET n = 1 WHERE EXISTS (SELECT length(1) FROM nosuch)",
        "UPDATE ej SET n = 1 RETURNING (SELECT length(1) FROM nosuch)",
        "DELETE FROM ej USING nosuch WHERE length(1) = 1",
        "DELETE FROM ej USING nosuch RETURNING length(1)",
        "DELETE FROM ej WHERE EXISTS (SELECT length(1) FROM nosuch)",
        "DELETE FROM ej WHERE EXISTS (SELECT n COLLATE \"C\" FROM nosuch)",
        "DELETE FROM ej RETURNING (SELECT length(1) FROM nosuch)",
        "INSERT INTO ck VALUES (1, 1) RETURNING (SELECT length(1) FROM nosuch)",
        "INSERT INTO ck VALUES (1, 1) ON CONFLICT (k) DO UPDATE SET n = (SELECT length(1) FROM nosuch)",
        "INSERT INTO ck VALUES (1, 1) ON CONFLICT (k) DO UPDATE SET n = 1 WHERE EXISTS (SELECT length(1) FROM nosuch)",
        "WITH q AS (SELECT 1 AS a) INSERT INTO ck VALUES (1, 1) ON CONFLICT (k) DO UPDATE SET n = (SELECT length(1) FROM q JOIN nosuch ON true)",
    ]
    .map(|sql| (sql, GONE)));
}

#[test]
fn a_relation_a_dml_level_does_not_miss_is_not() {
    all_refused(&[
        "UPDATE ej SET n = (SELECT 1 FROM nosuch) WHERE length(1) = 1",
        "UPDATE ej SET n = 1 WHERE length(1) = 1 RETURNING (SELECT 1 FROM nosuch)",
        "UPDATE ej SET n = 1 WHERE EXISTS (SELECT length(1) FROM ej WHERE EXISTS (SELECT 1 FROM nosuch))",
        "UPDATE ej SET n = length(1) FROM v",
        "DELETE FROM ej WHERE length(1) = 1 RETURNING (SELECT 1 FROM nosuch)",
        "DELETE FROM ej USING pg_class WHERE length(1) = 1",
        "INSERT INTO ck VALUES (1, 1) ON CONFLICT (k) DO UPDATE SET n = length(1) WHERE EXISTS (SELECT 1 FROM nosuch)",
        "INSERT INTO ck VALUES (1, 1) ON CONFLICT (k) DO UPDATE SET n = excluded.n + length(1)",
        "WITH q AS (SELECT 1 AS a) INSERT INTO ck VALUES (1, 1) ON CONFLICT (k) DO UPDATE SET n = (SELECT length(1) FROM q)",
        "WITH q AS (SELECT 1 AS a) INSERT INTO ck VALUES (1, 1) ON CONFLICT (k) DO UPDATE SET n = 1 WHERE EXISTS (SELECT length(1) FROM q)",
    ]
    .map(|sql| (sql, LENGTH)));
}

#[test]
fn a_refused_join_condition_is_pointed_at_in_the_whole_level() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "CREATE TABLE ej (x text, n int)");
    ok(&mut s, "CREATE TABLE eb (x boolean, t text)");
    ok(
        &mut s,
        "CREATE FUNCTION p(boolean) RETURNS boolean LANGUAGE sql AS $$SELECT $1$$",
    );
    let mut wrong = Vec::new();
    for (sql, at) in [
        (
            "SELECT p(true) FROM ej JOIN ej e2 ON p(e2.x) JOIN nosuch ON true",
            "38",
        ),
        (
            "SELECT p(true), length(1) FROM ej JOIN ej e2 ON p(e2.x) JOIN nosuch ON true",
            "49",
        ),
        (
            "SELECT p(true) FROM ej JOIN ej e2 ON p(true) AND p(e2.x) JOIN nosuch ON true",
            "50",
        ),
        (
            "SELECT p(true) FROM ej JOIN ej e2 ON p(e2.x) JOIN nosuch ON true WHERE p(true)",
            "38",
        ),
        (
            "SELECT * FROM (SELECT p(true) FROM ej a JOIN ej b ON p(b.x) JOIN ej c ON EXISTS (SELECT 1 FROM nosuch)) d",
            "54",
        ),
        (
            "SELECT x FROM ej WHERE EXISTS (SELECT p(true) FROM ej a JOIN ej b ON p(b.x) JOIN nosuch ON true)",
            "70",
        ),
        (
            "SELECT p(true) FROM ej JOIN ej e2 ON p(e2.x) WHERE p(true)",
            "38",
        ),
        ("SELECT x, p(true) FROM ej GROUP BY 1, 2 HAVING p(x)", "48"),
        (
            "SELECT p(b.x) FROM ej a JOIN eb b ON p(t) JOIN nosuch ON true",
            "38",
        ),
        (
            "SELECT x FROM ej WHERE EXISTS (SELECT p(b.x) FROM ej a JOIN eb b ON p(t) JOIN nosuch ON true)",
            "69",
        ),
    ] {
        let (code, message, position) = refused(&mut s, sql);
        let answer = format!("{code} {message} {}", position.unwrap_or_default());
        if answer != format!("42883 function p(text) does not exist {at}") {
            wrong.push(format!("{sql}: {answer}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
