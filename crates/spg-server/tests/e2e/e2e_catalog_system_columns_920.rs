//! 9.2.0 — a catalog relation's system columns carry their types:
//! `pg_class.xmin` is an xid, `ctid` a tid, `tableoid` an oid, as on
//! PostgreSQL 18.6. They were appended as text, so `c.xmin = '1'::xid`
//! was refused with "operator does not exist: text = xid". And
//! `pg_replication_slots`, a view with an `xmin` column of its own, got a
//! second `xmin` beside it, so `x.xmin` in a join was ambiguous; a
//! relation with such a column carries no system columns, as a view has
//! none on PostgreSQL.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn catalog_system_columns_carry_their_types() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "CREATE TABLE t(a int)");
    ok(&mut s, "INSERT INTO t VALUES (1)");
    for (sql, want) in [
        (
            "SELECT pg_typeof(xmin), pg_typeof(ctid), pg_typeof(tableoid) FROM pg_class LIMIT 1",
            "xid|tid|oid",
        ),
        (
            "SELECT pg_typeof(c.xmin), pg_typeof(c.ctid), pg_typeof(c.tableoid) \
             FROM pg_class c, t LIMIT 1",
            "xid|tid|oid",
        ),
        (
            "SELECT count(*) > 0 FROM pg_class c WHERE c.xmin = '1'::xid",
            "t",
        ),
        (
            "SELECT count(*) > 0 FROM pg_class c, pg_namespace n \
             WHERE c.relnamespace = n.oid AND n.xmin = '1'::xid",
            "t",
        ),
        (
            "SELECT c.tableoid = 1259 FROM pg_class c, t WHERE c.relname = 'pg_class'",
            "t",
        ),
        ("SELECT xmax, cmin, cmax FROM pg_attribute LIMIT 1", "0|0|0"),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
}

#[test]
fn a_catalog_views_own_xmin_is_not_ambiguous() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    for sql in [
        "SELECT count(*) FROM pg_replication_slots x, pg_class c WHERE x.xmin = '1'::xid",
        "SELECT count(x.xmin) FROM pg_replication_slots x, pg_class c",
    ] {
        assert_eq!(ok(&mut s, sql), ["0"], "{sql}");
    }
    assert_eq!(
        ok(
            &mut s,
            "SELECT pg_typeof(x.xmin) FROM pg_replication_slots x \
             RIGHT JOIN pg_class c ON false LIMIT 1"
        ),
        ["xid"]
    );
}
