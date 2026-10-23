//! 9.2.0 — a subquery that reads the row around it runs its large-object
//! calls for each row, as PostgreSQL 18.6 does, before the sort: SPG
//! answered `function lo_create(bigint) does not exist`, or an internal
//! error in EXISTS. The same calls in a subquery that reads no outer row
//! run once. Its value keeps the subquery's type, a large-object call's
//! oid too, and an outer reference on the left of IN inside a correlated
//! subquery reads the outer row (SPG: `missing FROM-clause entry`).

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_correlated_subquery_runs_its_calls_for_each_row() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "create table d (o oid, n int)",
        "insert into d values (6001, 1), (6002, 2), (6003, 3)",
        "create table e (o oid)",
        "insert into e values (1)",
        "create table f (k int)",
        "insert into f values (1), (2)",
    ] {
        ok(&mut s, sql);
    }
    let rows: [(&str, &[&str]); 9] = [
        (
            "select n, (select lo_from_bytea(d.o, 'ab')) from d order by n",
            &["1|6001", "2|6002", "3|6003"],
        ),
        // `o` is e's: the subquery reads nothing of d's row and runs once
        (
            "select n, (select lo_from_bytea(o, 'x') from e) from d order by n",
            &["1|1", "2|1", "3|1"],
        ),
        (
            "select o, (select lo_get(d.o) from e where lo_put(d.o, 0, 'yz') is not null) \
             from d order by o",
            &["6001|\\x6162", "6002|\\x6162", "6003|\\x6162"],
        ),
        (
            "select n from d where n > 1 and exists (select 1 where lo_unlink(d.o) = 1) \
             order by n",
            &["2", "3"],
        ),
        (
            "select n, (select (select lo_create(d.n + 6010))) from d order by n",
            &["1|6011", "2|6012", "3|6013"],
        ),
        (
            "select n from d where d.n in (select lo_unlink(d.n + 6010) * 0 + d.n) order by n",
            &["1", "2", "3"],
        ),
        (
            "select d.n, f.k, (select lo_create(d.n * 10 + f.k + 60000)) \
             from d join f on f.k <= d.n where d.n < 3 order by 1, 2",
            &["1|1|60011", "2|1|60021", "2|2|60022"],
        ),
        (
            "update d set n = n + (select lo_unlink(d.n * 10 + 60001) from e) where n = 1",
            &[],
        ),
        (
            "delete from d where o = 6002 and exists \
             (select 1 where lo_unlink(d.n * 10 + 60002) = 1)",
            &[],
        ),
    ];
    for (sql, want) in rows {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    assert_eq!(
        ok(&mut s, "select o, n from d order by o"),
        ["6001|2", "6003|3"]
    );
    // the subquery runs on every row before the sort, its LIMIT then
    // keeping one
    let limited =
        "select o, (select lo_create(d.n + 6300) where d.n > 2) from d order by o limit 1";
    assert_eq!(ok(&mut s, limited), ["6001|NULL"]);
    let oids = "select string_agg(oid::text, ',' order by oid) from pg_largeobject_metadata";
    assert_eq!(one(&mut s, oids), "1,6001,6303,60021");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_correlated_subquery_keeps_its_type_and_reads_the_outer_row_left_of_in() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "create table d (o oid, n int)",
        "insert into d values (6001, 1), (6002, 2)",
        "create table e (m int)",
        "insert into e values (1), (2)",
        "select lo_from_bytea(o, 'abcde') from d",
    ] {
        ok(&mut s, sql);
    }
    let rows: [(&str, &[&str]); 6] = [
        (
            "select o, length((select lo_get(d.o) where lo_put(d.o, 0, 'z') is not null)), \
             pg_typeof((select lo_get(d.o) where lo_put(d.o, 0, 'y') is not null)) \
             from d order by o",
            &["6001|5|bytea", "6002|5|bytea"],
        ),
        (
            "select o, pg_typeof((select lo_get(d.o) where lo_put(d.o, 0, 'v') is null)) \
             from d order by o",
            &["6001|bytea", "6002|bytea"],
        ),
        (
            "select o, pg_typeof((select lo_create((d.o::int + 100)::oid))), \
             pg_typeof((select lo_unlink((d.o::int + 100)::oid))) from d order by o",
            &["6001|oid|integer", "6002|oid|integer"],
        ),
        (
            "select pg_typeof(lo_create(7001)), pg_typeof(lo_from_bytea(7002, 'a'))",
            &["oid|oid"],
        ),
        (
            "select n from d where exists (select 1 from e where d.n in (select m from e)) \
             order by n",
            &["1", "2"],
        ),
        (
            "select n, (select count(*) from e where d.n in (select m + 1 from e)) \
             from d order by n",
            &["1|0", "2|2"],
        ),
    ];
    for (sql, want) in rows {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "create table tt (v text)");
    ok(
        &mut s,
        "insert into tt values (pg_typeof(lo_create(7103))::text)",
    );
    assert_eq!(one(&mut s, "select v from tt"), "oid");
    child.kill().unwrap();
    child.wait().unwrap();
}
