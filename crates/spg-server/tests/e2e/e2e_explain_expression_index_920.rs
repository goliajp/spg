//! 9.2.0 — EXPLAIN names the expression index a condition on its
//! expression is served by, and prints an `Index Cond:` as PostgreSQL 18.6
//! prints it: the indexed side first, its constant typed. SPG named the
//! table's first B-tree index (`c_fr_idx` for `fcmp(s) = 5`) and printed
//! the condition as written. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_index_scan_names_its_index_and_prints_its_condition() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "create function fr(x int) returns int language plpgsql immutable as \
         $$ declare y numeric; begin y := x / 2.0; return y; end $$",
        "create function fcmp(s text) returns int language plpgsql immutable as \
         $$ declare r int; begin r := 0; if s < 'B' then r := 1; end if; return r; end $$",
        "create table c (s text, n int)",
        "insert into c select chr(97 + i % 3), i from generate_series(1, 3000) i",
        "create index on c (fr(n))",
        "create index on c (fcmp(s))",
        "create index on c (lower(s))",
        "analyze c",
        "create table d (s text, n int)",
        "insert into d select chr(97 + i % 3), i from generate_series(1, 3000) i",
        "create index on d (n)",
        "create index on d (s)",
        "analyze d",
        "set timezone = 'UTC'",
        "create table e (n int, d date, tz timestamptz, ts timestamp)",
        "insert into e select i, date '2026-01-01' + i, \
         timestamptz '2026-01-01 00:00+00' + i * interval '1 hour', \
         timestamp '2026-01-01' + i * interval '1 hour' from generate_series(1, 3000) i",
        "create index on e (n)",
        "create index on e (d)",
        "create index on e (tz)",
        "create index on e (ts)",
        "analyze e",
    ] {
        ok(&mut s, sql);
    }
    for (query, plan) in [
        (
            "select n from c where fr(n) = 2",
            &[
                "Index Scan using c_fr_idx on c",
                "  Index Cond: (fr(n) = 2)",
            ][..],
        ),
        (
            "select n from c where fcmp(s) = 5",
            &[
                "Index Scan using c_fcmp_idx on c",
                "  Index Cond: (fcmp(s) = 5)",
            ],
        ),
        (
            "select n from c where lower(s) = 'zz'",
            &[
                "Index Scan using c_lower_idx on c",
                "  Index Cond: (lower(s) = 'zz'::text)",
            ],
        ),
        (
            "select n from c where 5 = fcmp(s)",
            &[
                "Index Scan using c_fcmp_idx on c",
                "  Index Cond: (fcmp(s) = 5)",
            ],
        ),
        (
            "select n from d where 5 = n",
            &[
                "Index Only Scan using d_n_idx on d",
                "  Index Cond: (n = 5)",
            ],
        ),
        (
            "select n from d where 5 < n and n < 7",
            &[
                "Index Only Scan using d_n_idx on d",
                "  Index Cond: ((n > 5) AND (n < 7))",
            ],
        ),
        (
            "select n from d where 7 >= n and 6 <= n",
            &[
                "Index Only Scan using d_n_idx on d",
                "  Index Cond: ((n <= 7) AND (n >= 6))",
            ],
        ),
        (
            "select n from d where 'zz' = lower(s)",
            &["Seq Scan on d", "  Filter: ('zz'::text = lower(s))"],
        ),
        (
            "select n from e where 10 > n and n > 8",
            &[
                "Index Only Scan using e_n_idx on e",
                "  Index Cond: ((n < 10) AND (n > 8))",
            ],
        ),
        // a cast already folded into a date or a timestamp prints as a quoted one
        (
            "select n from e where d = '2026-01-02'::date",
            &[
                "Index Scan using e_d_idx on e",
                "  Index Cond: (d = '2026-01-02'::date)",
            ],
        ),
        (
            "select n from e where d = '2026-01-02'",
            &[
                "Index Scan using e_d_idx on e",
                "  Index Cond: (d = '2026-01-02'::date)",
            ],
        ),
        (
            "select n from e where tz = '2026-01-02 00:00+00'::timestamptz",
            &[
                "Index Scan using e_tz_idx on e",
                "  Index Cond: (tz = '2026-01-02 00:00:00+00'::timestamp with time zone)",
            ],
        ),
        (
            "select n from e where ts = '2026-01-02 01:00'::timestamp",
            &[
                "Index Scan using e_ts_idx on e",
                "  Index Cond: (ts = '2026-01-02 01:00:00'::timestamp without time zone)",
            ],
        ),
        (
            "select n from d where 'zz' = s",
            &[
                "Index Scan using d_s_idx on d",
                "  Index Cond: (s = 'zz'::text)",
            ],
        ),
    ] {
        assert_eq!(
            ok(&mut s, &format!("explain (costs off) {query}")),
            plan,
            "{query}"
        );
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
