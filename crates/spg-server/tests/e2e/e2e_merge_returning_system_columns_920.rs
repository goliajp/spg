//! 9.2.0 — MERGE … RETURNING reads the system columns of the row each
//! action leaves (an UPDATE's or INSERT's new version, a DELETE's removed
//! one), `old.` and `new.` columns and whole rows, and the target's alias,
//! which may be written with `AS`. SPG raised `column "ctid" does not
//! exist`, `column "__ret_old_ctid" does not exist`, and a syntax error at
//! `MERGE INTO t AS tt`. `t.*` leaves the system columns out, in a
//! SELECT as in RETURNING; a SELECT's `q.*` beside `q.ctid` spelled all
//! six out. Expected values are PostgreSQL 18.6's.

use crate::e2e_array_type_oids_v7400::column_type_oids;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn merge_returning_reads_system_columns() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE t (a int PRIMARY KEY, b text)");
    ok(&mut s, "INSERT INTO t VALUES (1, 'x'), (2, 'y')");
    for (sql, want) in [
        (
            "MERGE INTO t USING (VALUES (1), (9)) s(k) ON t.a = s.k \
             WHEN MATCHED THEN UPDATE SET b = 'm' \
             WHEN NOT MATCHED THEN INSERT VALUES (s.k, 'n') \
             RETURNING merge_action(), ctid, tableoid::regclass, a, xmax = 0 AS fresh",
            "UPDATE|(0,3)|t|1|t,INSERT|(0,4)|t|9|t",
        ),
        (
            "MERGE INTO t USING (VALUES (2)) s(k) ON t.a = s.k WHEN MATCHED THEN DELETE \
             RETURNING merge_action(), ctid, old.ctid, new.ctid, xmax <> 0 AS gone, OLD, NEW",
            "DELETE|(0,2)|(0,2)|NULL|t|(2,y)|NULL",
        ),
        (
            "MERGE INTO t AS tt USING (VALUES (1), (7)) s(k) ON tt.a = s.k \
             WHEN MATCHED THEN UPDATE SET b = 'q' \
             WHEN NOT MATCHED THEN INSERT VALUES (s.k, 'z') \
             RETURNING old.ctid, new.ctid, OLD, NEW, tt.ctid, tt.tableoid::regclass",
            "(0,3)|(0,5)|(1,m)|(1,q)|(0,5)|t,NULL|(0,6)|NULL|(7,z)|(0,6)|t",
        ),
        (
            "MERGE INTO t USING (VALUES (1)) s(k) ON t.a = s.k \
             WHEN MATCHED THEN UPDATE SET b = 'r' \
             RETURNING WITH (OLD AS o, NEW AS n) o.b, n.b, o.ctid, n.ctid, \
             pg_typeof(ctid), pg_typeof(n.xmin)",
            "q|r|(0,5)|(0,7)|tid|xid",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    // described as tid, tid and xid
    assert_eq!(
        column_type_oids(
            &mut s,
            "MERGE INTO t USING (VALUES (1)) s(k) ON t.a = s.k \
             WHEN MATCHED THEN UPDATE SET b = 'w' RETURNING ctid, old.ctid, new.xmin"
        ),
        [27, 27, 28]
    );
    ok(&mut s, "CREATE TABLE q (id int, v text)");
    ok(&mut s, "INSERT INTO q VALUES (1, 'x')");
    assert_eq!(one(&mut s, "SELECT q.*, q.ctid FROM q"), "1|x|(0,1)");
    let _ = child.kill();
    let _ = child.wait();
}
