//! 9.2.0 — records keep their collated order when a sort is large enough
//! to split across threads (more than 65,536 rows). The record comparison
//! reads the database collation from per-statement state on the thread
//! that runs the statement; a comparison made on a sort's helper thread
//! would not see it and would fall back to byte order, `(0,A0)` before
//! `(0,a0)`, on large inputs only. Expected digests are PostgreSQL 18.6's
//! for the same statements on an `en_US.utf8` database.

use crate::common;
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

const LOAD: &str = "insert into b select i, i % 7, (array['a','B','b','A'])[i % 4 + 1], \
     row(i % 50, (array['a','B','b','A','ab','Ab','a-b','aB'])[(i / 3) % 8 + 1] \
     || (i % 13)::text)::cp from generate_series(1, 80000) i";

#[test]
fn records_sort_in_collated_order_across_threads() {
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
    // a debug server spends about 7 s of CPU on the load and up to 3 s on
    // each sort; a suite at nice 10 beside busier work gets a few percent
    // of a core, which stretches the load past a minute while it keeps
    // making progress, so the read timeout only guards against a hang
    s.set_read_timeout(Some(std::time::Duration::from_secs(600)))
        .unwrap();
    ok(&mut s, "create type cp as (x int, y text)");
    ok(&mut s, "create table b(id int, g int, h text, r cp)");
    ok(&mut s, LOAD);
    assert_eq!(ok(&mut s, "show max_parallel_workers_per_gather"), ["2"]);
    for (sql, want) in [
        (
            "select md5(string_agg(g || ':' || r::text, ',')) \
             from (select g, r from b order by g, r) s",
            "80ee5425708a72659d5ae180213b94a2",
        ),
        (
            "select md5(string_agg(h || ':' || r::text, ',')) \
             from (select h, r from b order by h, r) s",
            "549c58395106f86c2299c1612df916de",
        ),
        (
            "select md5(string_agg(r::text, ',')) from (select r from b order by r) s",
            "bab4179911f3e8cc3814be13d8f6cf85",
        ),
        (
            "select md5(string_agg(r::text, ',')) from (select r from b order by r desc) s",
            "fa3224fc93ce0a0a68bdfdb2e6e93910",
        ),
        (
            "select md5(array_agg(r order by r)::text) from b",
            "96b23df9ededeccb74b7549c2c2d977f",
        ),
        (
            "select string_agg(g || ':' || r::text, ' ') \
             from (select g, r from b order by g, r limit 4) s",
            "0:(0,a0) 0:(0,a0) 0:(0,A0) 0:(0,a1)",
        ),
    ] {
        assert_eq!(ok(&mut s, sql).join(","), want, "{sql}");
    }
    // the rows a client reads take the server's streaming sort: the same
    // with helper threads as on one thread
    for (sql, head) in [
        (
            "select g, r from b order by g, r",
            "0|(0,a0) 0|(0,a0) 0|(0,A0)",
        ),
        (
            "select h, r from b order by h, r",
            "a|(0,a0) a|(0,a0) a|(0,a0)",
        ),
        ("select r from b order by r", "(0,a0) (0,a0) (0,a0)"),
    ] {
        let parallel = ok(&mut s, sql);
        assert_eq!(parallel[..3].join(" "), head, "{sql}");
        ok(&mut s, "set max_parallel_workers_per_gather = 0");
        let serial = ok(&mut s, sql);
        ok(&mut s, "reset max_parallel_workers_per_gather");
        assert_eq!(parallel.len(), 80_000, "{sql}");
        assert!(parallel == serial, "{sql}: threads changed the order");
    }
}
