//! 9.2.0 — a column a derived table does not have is refused before a row
//! is read, as on PostgreSQL.
//!
//! `SELECT … FROM (SELECT * FROM lj) x WHERE x.nosuch = 1` answered zero
//! rows over an empty table, `ORDER BY x.nosuch` and `WHERE nosuch = 1`
//! were never refused there, and `count(*) … WHERE x.nosuch IS NULL`
//! answered 0. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_derived_tables_columns_are_known_before_any_row() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE lj (id int, v int)");
    let refused = [
        (
            "SELECT x.id FROM (SELECT * FROM lj) x WHERE x.nosuch = 1",
            "42703 column x.nosuch does not exist",
        ),
        (
            "SELECT x.id FROM (SELECT * FROM lj) x ORDER BY x.nosuch",
            "42703 column x.nosuch does not exist",
        ),
        (
            "SELECT x.id FROM (SELECT * FROM lj) x GROUP BY x.nosuch",
            "42703 column x.nosuch does not exist",
        ),
        (
            "SELECT count(*) FROM (SELECT * FROM lj) x WHERE x.nosuch IS NULL",
            "42703 column x.nosuch does not exist",
        ),
        (
            "SELECT x.id FROM (SELECT * FROM lj) x WHERE nosuch = 1",
            "42703 column \"nosuch\" does not exist",
        ),
        (
            "SELECT x.nosuch FROM (SELECT * FROM lj) x",
            "42703 column x.nosuch does not exist",
        ),
        (
            "SELECT x.id FROM (VALUES (1)) x(id) WHERE x.nosuch = 1",
            "42703 column x.nosuch does not exist",
        ),
        (
            "SELECT x.a FROM (SELECT 1 a, 2 b) x(c)",
            "42703 column x.a does not exist",
        ),
        (
            "SELECT x.id FROM (SELECT * FROM lj) x JOIN lj ON lj.id = x.nosuch",
            "42703 column x.nosuch does not exist",
        ),
        (
            "SELECT x.z FROM (SELECT l.* FROM lj l, (SELECT 1 z) m) x",
            "42703 column x.z does not exist",
        ),
        (
            "SELECT x.ctid FROM (SELECT * FROM lj) x",
            "42703 column x.ctid does not exist",
        ),
        (
            "SELECT ctid FROM (SELECT * FROM lj) x",
            "42703 column \"ctid\" does not exist",
        ),
        (
            "SELECT x.id FROM (SELECT * FROM lj) x WHERE x.xmin IS NULL",
            "42703 column x.xmin does not exist",
        ),
        (
            "SELECT x.id FROM (SELECT * FROM lj) x JOIN lj ON x.ctid = lj.ctid",
            "42703 column x.ctid does not exist",
        ),
        (
            "SELECT x.c FROM (SELECT 1 a) x(c, d)",
            "42P10 table \"x\" has 1 columns available but 2 columns specified",
        ),
        (
            "SELECT x.d FROM (SELECT 1 a) x(c, d)",
            "42P10 table \"x\" has 1 columns available but 2 columns specified",
        ),
    ];
    for (sql, want) in refused {
        assert_eq!(err(&mut s, sql), want, "{sql} (empty)");
    }
    ok(&mut s, "INSERT INTO lj VALUES (1, 10), (2, 20)");
    for (sql, want) in refused {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    for (sql, want) in [
        (
            "SELECT x.c, x.b FROM (SELECT 1 a, 2 b) x(c) WHERE x.c = 1",
            &["1|2"][..],
        ),
        (
            "SELECT x.id FROM (SELECT l.* FROM lj l) x ORDER BY x.id",
            &["1", "2"],
        ),
        (
            "SELECT y.v FROM (SELECT * FROM (SELECT * FROM lj) x) y ORDER BY 1",
            &["10", "20"],
        ),
        (
            "SELECT x.id AS k FROM (SELECT * FROM lj) x ORDER BY k",
            &["1", "2"],
        ),
        (
            "SELECT x FROM (SELECT * FROM lj) x ORDER BY 1",
            &["(1,10)", "(2,20)"],
        ),
        (
            "SELECT x.id, s.n FROM (SELECT * FROM lj) x, LATERAL (SELECT x.v * 2 AS n) s ORDER BY 1",
            &["1|20", "2|40"],
        ),
        ("SELECT v.column1 FROM (VALUES (7)) v", &["7"]),
        (
            "SELECT x.id FROM (SELECT tableoid, id FROM lj) x WHERE x.tableoid <> 0 ORDER BY 1",
            &["1", "2"],
        ),
        (
            "SELECT m.ordinality FROM regexp_matches('ab', 'a') WITH ORDINALITY m",
            &["1"],
        ),
        ("SELECT x.\"?column?\" FROM (SELECT 1 + 1) x", &["2"]),
        (
            "SELECT x.id FROM (SELECT * FROM lj UNION ALL SELECT * FROM lj) x WHERE x.v = 10",
            &["1", "1"],
        ),
        (
            "SELECT x.z FROM (WITH lj AS (SELECT 1 z) SELECT * FROM lj) x",
            &["1"],
        ),
        (
            "SELECT x.id FROM (SELECT l.*, m.* FROM lj l, (SELECT 1 z) m) x WHERE x.z = 1 ORDER BY 1",
            &["1", "2"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
