//! 9.2.0 — the bounds of a range over a composite type compare as records,
//! field by field, a text field under the database's collation: they were
//! compared as their text, so `cr(row(1,'a'), row(10,'b'))` was refused as
//! misordered and `@>` missed records inside the range. Expected values are
//! PostgreSQL 18.6's on an `en_US.utf8` database.

use crate::common;
use crate::e2e_drop_column_920::err;
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

#[test]
fn composite_bounds_compare_as_records() {
    let dir = unique_dir();
    let start = || {
        let (child, addrs) = common::ServerBuilder::new()
            .arg_path(&dir.join("d.spgdb"))
            .arg("-")
            .arg_path(&dir.join("d.wal"))
            .with_pgwire()
            .env("SPG_LC_COLLATE", "en_US.utf8")
            .spawn();
        let guard = common::ChildGuard(child);
        (guard, connect(&addrs.pgwire.expect("pgwire")))
    };
    let (guard, mut s) = start();
    for sql in [
        "create type cp as (x int, y text)",
        "create type cr as range (subtype = cp)",
        "create table crt(id int, v cr)",
        "insert into crt values (1, cr(row(1,'a'), row(10,'b'))), \
         (2, cr(row(1,'A'), row(1,'b'))), (3, cr(row(1,'B'), row(2,'a'))), (4, 'empty')",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "select cr(row(1,'a'), row(2,'b')) @> row(1,'z')::cp, \
             cr(row(1,'a'), row(10,'b')) @> row(9,'z')::cp, \
             cr(row(1,'a'), row(1,'B')) @> row(1,'b')::cp, \
             cr(row(1,'a'), row(1,null)) @> row(1,'z')::cp",
            "t|t|t|t",
        ),
        (
            "select cr(row(1,'a'), row(1,'B')), cr(row(1,null), row(2,'a'))",
            "[\"(1,a)\",\"(1,B)\")|[\"(1,)\",\"(2,a)\")",
        ),
        (
            "select cr(row(1,'a'), row(1,'b')) && cr(row(1,'B'), row(1,'c')), \
             '[\"(1,a)\",\"(1,B)\"]'::cr @> '(1,b)'::cp",
            "f|t",
        ),
        (
            "select string_agg(id::text, ',' order by v) from crt",
            "4,1,2,3",
        ),
        (
            "select string_agg(id::text, ',' order by id) from crt where v @> row(1,'b')::cp",
            "1",
        ),
        (
            "select cr(row(1,'a'), row(1,'b')) * cr(row(1,'A'), row(1,'B')), \
             cr(row(1,'a'), row(1,'b')) + cr(row(1,'A'), row(1,'B'))",
            "[\"(1,A)\",\"(1,b)\")|[\"(1,a)\",\"(1,B)\")",
        ),
    ] {
        assert_eq!(ok(&mut s, sql).join(","), want, "{sql}");
    }
    for sql in [
        "select cr(row(1,'B'), row(1,'a'))",
        "select '[\"(1,B)\",\"(1,a)\"]'::cr",
    ] {
        let e = err(&mut s, sql);
        assert!(
            e.contains("range lower bound must be less than or equal to range upper bound"),
            "{sql}: {e}"
        );
    }
    // the range type keeps its record subtype across a checkpoint and a restart
    ok(&mut s, "CHECKPOINT");
    drop(guard);
    let (_guard, mut s) = start();
    for (sql, want) in [
        (
            "select string_agg(id::text, ',' order by v) from crt",
            "4,1,2,3",
        ),
        (
            "select string_agg(id::text, ',' order by id) from crt where v @> row(1,'b')::cp",
            "1",
        ),
    ] {
        assert_eq!(ok(&mut s, sql).join(","), want, "{sql}");
    }
}
