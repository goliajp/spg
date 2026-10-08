//! 9.2.0 — RETURNING reads a row's system columns as a SELECT does:
//! `tableoid`, `ctid`, `xmin`, `xmax`, `cmin`, `cmax`, bare or qualified
//! by the target or its alias, from INSERT, UPDATE, DELETE and ON
//! CONFLICT. They raised `column "tableoid" does not exist`. Expected
//! values are PostgreSQL 18.6's.

use crate::e2e_array_type_oids_v7400::column_type_oids;
use crate::e2e_drop_column_920::{one, reconnect, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn returning_reads_system_columns() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE t44 (a int PRIMARY KEY, b text)");
    assert_eq!(
        one(
            &mut s,
            "INSERT INTO t44 VALUES (1, 'x') RETURNING tableoid::regclass, ctid, a"
        ),
        "t44|(0,1)|1"
    );
    let ret = one(
        &mut s,
        "INSERT INTO t44 VALUES (2, 'y') RETURNING ctid, cmin, cmax, xmax, xmin::text",
    );
    let xmin = one(&mut s, "SELECT xmin::text FROM t44 WHERE a = 2");
    assert_eq!(ret, format!("(0,2)|0|0|0|{xmin}"));
    // an UPDATE that leaves every key alone, and one that changes the key
    assert_eq!(
        one(
            &mut s,
            "UPDATE t44 SET b = 'z' WHERE a = 1 RETURNING tableoid::regclass, ctid, t44.ctid, b"
        ),
        "t44|(0,3)|(0,3)|z"
    );
    assert_eq!(
        one(
            &mut s,
            "UPDATE t44 AS u SET a = a + 10 WHERE a = 2 RETURNING u.tableoid::regclass, ctid, a"
        ),
        "t44|(0,4)|12"
    );
    assert_eq!(
        one(
            &mut s,
            "INSERT INTO t44 VALUES (1, 'v') ON CONFLICT (a) DO UPDATE SET b = 'v' \
             RETURNING ctid, xmax = 0 AS fresh"
        ),
        "(0,5)|f"
    );
    assert_eq!(
        one(
            &mut s,
            "INSERT INTO t44 VALUES (3, 'n') ON CONFLICT (a) DO UPDATE SET b = 'n' \
             RETURNING ctid, xmax = 0 AS fresh"
        ),
        "(0,6)|t"
    );
    assert_eq!(
        one(
            &mut s,
            "DELETE FROM t44 WHERE a = 3 RETURNING ctid, xmax <> 0 AS gone, a"
        ),
        "(0,6)|t|3"
    );
    assert_eq!(
        one(
            &mut s,
            "WITH d AS (DELETE FROM t44 WHERE a = 12 RETURNING ctid, a) SELECT * FROM d"
        ),
        "(0,4)|12"
    );
    assert_eq!(
        one(
            &mut s,
            "UPDATE t44 SET b = 'q' RETURNING pg_typeof(ctid), pg_typeof(xmin), \
             pg_typeof(xmax), pg_typeof(cmin), pg_typeof(tableoid)"
        ),
        "tid|xid|xid|cid|oid"
    );
    // in a transaction beside another connection, the write that latches
    let _other = reconnect(&dir);
    ok(&mut s, "BEGIN");
    assert_eq!(
        one(
            &mut s,
            "UPDATE t44 SET b = 'k' WHERE a = 1 RETURNING ctid, b"
        ),
        "(0,8)|k"
    );
    ok(&mut s, "COMMIT");
    assert_eq!(one(&mut s, "SELECT ctid FROM t44 WHERE a = 1"), "(0,8)");
    // described as tid, xid, xid, cid and oid
    assert_eq!(
        column_type_oids(
            &mut s,
            "UPDATE t44 SET b = 'r' RETURNING ctid, xmin, xmax, cmin, tableoid"
        ),
        [27, 28, 28, 29, 26]
    );
    // each row names the partition it is in
    ok(&mut s, "CREATE TABLE p44 (k int) PARTITION BY RANGE (k)");
    ok(
        &mut s,
        "CREATE TABLE p44a PARTITION OF p44 FOR VALUES FROM (0) TO (10)",
    );
    ok(
        &mut s,
        "CREATE TABLE p44b PARTITION OF p44 FOR VALUES FROM (10) TO (20)",
    );
    assert_eq!(
        one(
            &mut s,
            "INSERT INTO p44 VALUES (1), (15) RETURNING tableoid::regclass, k"
        ),
        "p44a|1,p44b|15"
    );
    assert_eq!(
        one(
            &mut s,
            "UPDATE p44 SET k = k RETURNING tableoid::regclass, ctid, k"
        ),
        "p44a|(0,2)|1,p44b|(0,2)|15"
    );
    assert_eq!(
        one(&mut s, "DELETE FROM p44 RETURNING tableoid::regclass, k"),
        "p44a|1,p44b|15"
    );
    let _ = child.kill();
    let _ = child.wait();
}
