//! 9.2.0 — system columns in a statement that reads more than one
//! relation. A join raised `column "ctid" does not exist`; and the
//! deduplication idiom `DELETE FROM t a USING t b WHERE a.ctid < b.ctid
//! AND a.k = b.k`, which lowers to a correlated EXISTS, deleted nothing
//! and said so without an error, as did the same `UPDATE … FROM`: the
//! target row carried its system columns only when the WHERE named one
//! outside a subquery, and then only `ctid`. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn system_columns_reach_joins_and_correlated_writes() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE a (id int, v text)",
        "CREATE TABLE b (id int)",
        "INSERT INTO a VALUES (1, 'x')",
        "INSERT INTO b VALUES (1)",
        "CREATE TABLE p (k int) PARTITION BY RANGE (k)",
        "CREATE TABLE p1 PARTITION OF p FOR VALUES FROM (0) TO (10)",
        "INSERT INTO p VALUES (1)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT a.* FROM a JOIN b ON a.id = b.id WHERE a.ctid = '(0,1)'",
            "1|x",
        ),
        (
            "SELECT a.id, a.ctid, b.ctid, a.tableoid::regclass, b.tableoid::regclass \
             FROM a JOIN b ON a.id = b.id",
            "1|(0,1)|(0,1)|a|b",
        ),
        (
            "SELECT * FROM a x LEFT JOIN b y ON x.id = y.id \
             WHERE x.xmin::text <> '' AND y.ctid IS NOT NULL",
            "1|x|1",
        ),
        (
            "SELECT count(*) FROM a, b WHERE a.ctid < b.ctid OR a.ctid = b.ctid",
            "1",
        ),
        (
            "SELECT p.tableoid::regclass, a.ctid FROM p JOIN a ON p.k = a.id",
            "p1|(0,1)",
        ),
        // named only in ON, and a string literal read as a tid on either side
        (
            "SELECT b.id FROM b JOIN a ON true WHERE a.ctid = '(0,1)'",
            "1",
        ),
        ("SELECT b.id FROM b JOIN a ON a.ctid = '(0,1)'", "1"),
        (
            "SELECT x.id FROM (SELECT 1 id) x JOIN a ON a.ctid = '(0,1)'",
            "1",
        ),
        ("SELECT y.ctid = '(0,1)' FROM (SELECT ctid FROM a) y", "t"),
        ("SELECT '(0,1)' > y.ctid FROM (SELECT ctid FROM a) y", "f"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    assert_eq!(
        err(&mut s, "SELECT y.ctid = 'abc' FROM (SELECT ctid FROM a) y"),
        "22P02 invalid input syntax for type tid: \"abc\""
    );
    // the deduplication idiom, past nine rows so a tid is not compared as text
    ok(&mut s, "CREATE TABLE d (k int, v int)");
    ok(
        &mut s,
        "INSERT INTO d SELECT g % 3, g FROM generate_series(1, 12) g",
    );
    ok(
        &mut s,
        "DELETE FROM d a USING d b WHERE a.ctid < b.ctid AND a.k = b.k",
    );
    assert_eq!(
        one(&mut s, "SELECT k, v, ctid FROM d ORDER BY k"),
        "0|12|(0,12),1|10|(0,10),2|11|(0,11)"
    );
    ok(&mut s, "CREATE TABLE e (k int, v text)");
    ok(&mut s, "INSERT INTO e VALUES (1, 'x'), (1, 'y')");
    ok(
        &mut s,
        "UPDATE e SET v = 'z' FROM e f WHERE e.ctid > f.ctid AND e.k = f.k",
    );
    assert_eq!(one(&mut s, "SELECT k, v FROM e ORDER BY v"), "1|x,1|z");
    // any of the six, not only ctid
    ok(
        &mut s,
        "DELETE FROM e WHERE tableoid = 'e'::regclass AND v = 'x'",
    );
    assert_eq!(one(&mut s, "SELECT k, v FROM e"), "1|z");
    let _ = child.kill();
    let _ = child.wait();
}
