//! 9.2.0 — RETURNING reads both row images as PostgreSQL 18 does: their
//! system columns (`old.ctid` the replaced version, `new.ctid` the one
//! written, NULL on a side with no row), the whole rows `OLD` and `NEW`,
//! and `RETURNING WITH (OLD AS o, NEW AS n)` renaming them. SPG raised
//! `column "__ret_old_ctid" does not exist`, `column "old" does not
//! exist` and a syntax error. A table's own column named `new` still
//! wins over the row. Expected values are PostgreSQL 18.6's.

use crate::e2e_array_type_oids_v7400::{column_type_oids, row_description};
use crate::e2e_drop_column_920::{one, reconnect, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn returning_reads_the_old_and_new_images() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE t (a int PRIMARY KEY, b text)");
    ok(&mut s, "INSERT INTO t VALUES (1, 'x'), (2, 'y')");
    for (sql, want) in [
        (
            "UPDATE t SET b = 'z' WHERE a = 1 RETURNING old.ctid, new.ctid, ctid, \
             old.tableoid::regclass, new.tableoid::regclass, old.cmin, new.cmax",
            "(0,1)|(0,3)|(0,3)|t|t|0|0",
        ),
        (
            "UPDATE t SET b = 'q' WHERE a = 2 RETURNING old.xmin::text = new.xmin::text, \
             old.xmax::text = new.xmin::text, new.xmax",
            "f|t|0",
        ),
        (
            "INSERT INTO t VALUES (3, 'n') RETURNING old.ctid, new.ctid, old.tableoid, \
             new.tableoid::regclass, old.xmin, old.xmax",
            "NULL|(0,5)|NULL|t|NULL|NULL",
        ),
        (
            "DELETE FROM t WHERE a = 3 RETURNING old.ctid, new.ctid, new.tableoid, \
             old.tableoid::regclass",
            "(0,5)|NULL|NULL|t",
        ),
        (
            "INSERT INTO t VALUES (1, 'v') ON CONFLICT (a) DO UPDATE SET b = 'v' \
             RETURNING old.ctid, new.ctid, old.b, new.b",
            "(0,3)|(0,6)|z|v",
        ),
        (
            "UPDATE t AS u SET b = 'w' WHERE a = 2 RETURNING old.ctid, new.ctid, u.ctid",
            "(0,4)|(0,7)|(0,7)",
        ),
        (
            "UPDATE t SET b = 'k' WHERE a = 2 RETURNING OLD AS o, NEW, old.b, \
             pg_typeof(old.ctid), pg_typeof(new.xmin)",
            "(2,w)|(2,k)|w|tid|xid",
        ),
        (
            "UPDATE t SET b = 'm' WHERE a = 2 RETURNING WITH (OLD AS p, NEW AS c) \
             p.b, c.b, c.*, p.ctid, c.ctid",
            "k|m|2|m|(0,8)|(0,9)",
        ),
        (
            "INSERT INTO t VALUES (5, 'f') RETURNING WITH (OLD AS p) p.a, new.a",
            "NULL|5",
        ),
        (
            "DELETE FROM t WHERE a = 5 RETURNING WITH (NEW AS c, OLD AS p) p.*, c.a",
            "5|f|NULL",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "CREATE TABLE w (a int, new boolean)");
    assert_eq!(
        one(
            &mut s,
            "INSERT INTO w VALUES (1, true) RETURNING new, old, w.new"
        ),
        "t|NULL|t"
    );
    assert_eq!(
        one(&mut s, "UPDATE w SET a = 2 RETURNING new, new.a, old.new"),
        "t|2|t"
    );
    // in a transaction beside another connection, the write that latches
    let _other = reconnect(&dir);
    ok(&mut s, "CREATE TABLE lt (a int PRIMARY KEY, b text)");
    ok(&mut s, "INSERT INTO lt VALUES (1, 'x')");
    ok(&mut s, "BEGIN");
    assert_eq!(
        one(
            &mut s,
            "UPDATE lt SET b = 'y' WHERE a = 1 RETURNING old.ctid, new.ctid, old.b"
        ),
        "(0,1)|(0,2)|x"
    );
    ok(&mut s, "COMMIT");
    // the rows are named as written, or by their alias
    assert_eq!(
        row_description(
            &mut s,
            "UPDATE lt SET b = 'z' RETURNING OLD, NEW AS n, old.ctid"
        )
        .into_iter()
        .map(|(name, _)| name)
        .collect::<Vec<_>>(),
        ["old", "n", "ctid"]
    );
    // described as tid and xid
    assert_eq!(
        column_type_oids(&mut s, "UPDATE w SET a = 4 RETURNING old.ctid, new.xmin"),
        [27, 28]
    );
    let _ = child.kill();
    let _ = child.wait();
}

// `old` and `new` name the row images in RETURNING only: a WHERE or SET that
// reads them is refused whether or not the statement returns, and writes
// nothing. SPG ran `where old.a = 1` against the row.
#[test]
fn only_returning_sees_old_and_new() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE t (a int, b int)");
    ok(&mut s, "INSERT INTO t VALUES (1, 2)");
    for sql in [
        "UPDATE t SET a = old.a + 1",
        "UPDATE t SET a = 5 WHERE old.a = 1",
        "UPDATE t SET a = 5 WHERE new.a = 1 RETURNING new.a",
        "UPDATE t SET a = old.a RETURNING new.a",
        "DELETE FROM t WHERE old.a = 1",
        "DELETE FROM t WHERE old.a = 1 RETURNING old.a",
    ] {
        let table = if sql.contains("new.a = 1") {
            "new"
        } else {
            "old"
        };
        assert_eq!(
            err_detail(&mut s, sql).0,
            format!("42P01 missing FROM-clause entry for table \"{table}\""),
            "{sql}"
        );
    }
    assert_eq!(one(&mut s, "SELECT a || '|' || b FROM t"), "1|2");
    assert_eq!(
        one(&mut s, "UPDATE t SET a = 7 RETURNING old.a, new.a"),
        "1|7"
    );
    assert_eq!(one(&mut s, "DELETE FROM t RETURNING old.a"), "7");
    let _ = child.kill();
    let _ = child.wait();
}
