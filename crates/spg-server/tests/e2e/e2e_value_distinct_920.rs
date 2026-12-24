//! 9.2.0 — `DISTINCT` and the set operations over arrays, jsonb, ranges
//! and intervals take time in proportion to the rows, and values that are
//! equal but spelled differently count once. Arrays, jsonb and ranges all
//! shared one hash bucket, so each row was compared with every distinct
//! value seen before it; intervals hashed their months, days and
//! microseconds apart, so `'1 day'` and `'24 hours'` stayed two rows. The
//! connection reads with a timeout, so a regression fails rather than
//! hangs; every expected answer is PostgreSQL 18.6's for the same statement.

use crate::common;
use crate::e2e_table_locks_920::{connect, ok, unique_dir};
use std::time::Duration;

const READ_TIMEOUT: Duration = Duration::from_secs(300);

#[test]
fn distinct_values_are_found_by_hash() {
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
    s.set_read_timeout(Some(READ_TIMEOUT)).unwrap();
    ok(
        &mut s,
        "create table v(id int, a int[], j jsonb, r int4range, iv interval)",
    );
    // 20,000 distinct values of each type
    ok(
        &mut s,
        "insert into v select i, array[i, case when i % 3 = 0 then null else i % 7 end], \
         jsonb_build_object('k', i, 'v', (i % 10)::numeric / 4, 'w', array[i % 5]), \
         int4range(i, i + 2), make_interval(days => i) from generate_series(1, 20000) i",
    );
    // a quarter of them again, each spelled another way
    ok(
        &mut s,
        "insert into v select id + 20000, a, jsonb_build_object('w', array[id % 5], \
         'v', (id % 10)::numeric / 4, 'k', id), int4range(id - 1, id + 1, '(]'), \
         make_interval(hours => 24 * id) from v where id % 4 = 0",
    );
    for (sql, want) in [
        (
            "select count(*), md5(string_agg(x::text, ',')) \
             from (select distinct a x from v order by 1) s",
            "20000|4d562994dba38b01472fc26846b09715",
        ),
        (
            "select count(*), md5(string_agg(x::text, ',')) \
             from (select distinct j x from v order by 1) s",
            "20000|c0517fe87d0f112981688bb1764f4d46",
        ),
        (
            "select count(*), md5(string_agg(x::text, ',')) \
             from (select distinct r x from v order by 1) s",
            "20000|44531be6944d3c51e26d2e96553b7a75",
        ),
        (
            "select count(*) from (select distinct iv from v) s",
            "20000",
        ),
        (
            "select count(*), md5(string_agg(x::text, ',' order by x)) \
             from (select a x from v union select a from v) s",
            "20000|4d562994dba38b01472fc26846b09715",
        ),
        (
            "select count(*) from (select j from v intersect \
             select j from v where id <= 20000) s",
            "20000",
        ),
        (
            "select count(*) from (select r from v except \
             select r from v where id % 2 = 0) s",
            "10000",
        ),
    ] {
        assert_eq!(ok(&mut s, sql).join(","), want, "{sql}");
    }
}

#[test]
fn equal_values_count_once() {
    let dir = unique_dir();
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .spawn();
    let _guard = common::ChildGuard(child);
    let mut s = connect(&addrs.pgwire.expect("pgwire"));
    s.set_read_timeout(Some(READ_TIMEOUT)).unwrap();
    for (values, want) in [
        (
            "('{\"a\":1,\"b\":2}'::jsonb), ('{\"b\":2,\"a\":1}'), ('{\"a\":1.0}'), \
             ('{\"a\":1.00}'), ('{\"a\":1}'), ('[1,2.50]'), ('[1.0,2.5]')",
            "3",
        ),
        (
            "(int4range(1,3)), (int4range(0,2,'(]')), (int4range(1,3,'[]')), \
             (int4range(5,5)), (int4range(7,7)), (int4range(null,3)), \
             (int4range(null,2,'[]'))",
            "4",
        ),
        (
            "(array[1,null]), (array[1,null]), (array[null,1]), ('[0:1]={1,2}'::int[]), \
             (array[1,2])",
            "4",
        ),
        (
            "(array[1.0,2]::numeric[]), (array[1.00,2.000]::numeric[]), \
             (array[1,2]::numeric[])",
            "1",
        ),
        (
            "('1 day'::interval), ('24 hours'), ('1 mon'), ('30 days'), ('720 hours'), \
             ('1 day 1 hour')",
            "3",
        ),
        (
            "(numrange(1.0,2.0)), (numrange(1.00,2)), (numrange(1,2,'[]'))",
            "2",
        ),
        (
            "('{[1,3),[3,5)}'::int4multirange), ('{[1,5)}'), ('{[1,4]}'), ('{}'), \
             ('{[2,2)}')",
            "2",
        ),
    ] {
        let sql = format!("select count(*) from (select distinct x from (values {values}) v(x)) s");
        assert_eq!(ok(&mut s, &sql), [want], "{sql}");
    }
}
