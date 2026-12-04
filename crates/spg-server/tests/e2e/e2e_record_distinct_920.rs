//! 9.2.0 — `DISTINCT` and `UNION` over records take time in proportion to
//! the rows, not to the rows times the records kept. Every record shared
//! one hash bucket, so each row was compared with every distinct record
//! seen before it: 300,000 rows of 5,200 distinct records took 40 s in a
//! release build and did not finish in ten minutes in a debug one, where
//! PostgreSQL 18.6 takes 0.2 s. The connection reads with a 60 s timeout,
//! so a regression fails rather than hangs; the expected digests are
//! PostgreSQL 18.6's for the same statements on an `en_US.utf8` database.

use crate::common;
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

#[test]
fn distinct_records_are_found_by_hash() {
    let dir = unique_dir();
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .env("SPG_LC_COLLATE", "en_US.utf8")
        .spawn();
    let _guard = common::ChildGuard(child);
    let mut s = connect(&addrs.pgwire.expect("pgwire"));
    ok(&mut s, "create type cp as (x int, y text)");
    ok(&mut s, "create table b(id int, r cp)");
    // 15,000 distinct records, a third of them twice
    ok(
        &mut s,
        "insert into b select i, row(i % 50, (array['a','B','b','A','ab','Ab','a-b','aB'])\
         [i % 8 + 1] || i::text)::cp from generate_series(1, 15000) i",
    );
    ok(
        &mut s,
        "insert into b select id + 15000, r from b where id % 3 = 0",
    );
    // one comparison per pair of records took over two minutes for the
    // first statement in a debug build
    let want = "15000|786f0bdbe61750e43b4e2bf3bdeaebf1";
    for sql in [
        "select count(*), md5(string_agg(r::text, ',')) \
         from (select distinct r from b order by r) s",
        "select count(*), md5(string_agg(r::text, ',' order by r)) \
         from (select r from b union select r from b) s",
    ] {
        assert_eq!(ok(&mut s, sql).join(","), want, "{sql}");
    }
    ok(&mut s, "set work_mem = '64kB'");
    let sql = "select count(*), md5(string_agg(r::text, ',')) \
               from (select distinct r from b order by r) s";
    assert_eq!(ok(&mut s, sql).join(","), want, "{sql}");
    assert_eq!(
        ok(&mut s, "select count(*) from (select distinct r from b) s"),
        ["15000"]
    );
}
