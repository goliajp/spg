//! 9.2.0 — a scan's own conditions print without qualifiers.
//!
//! `EXPLAIN SELECT * FROM p WHERE p.id = 1` showed `Filter: (p.id = 1)`,
//! and a schema-qualified table `Filter: (s.q.id = 1)`. PostgreSQL 18.6
//! prints a scan's Filter and Index Cond unqualified, however the column
//! was written.

use crate::common;
use crate::e2e_error_position_900::{open, run};
use crate::e2e_table_locks_920::ok;

#[test]
fn scan_conditions_print_unqualified() {
    let dir = common::tmp_base().join(format!("spg-e2e-explain-quals-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE TABLE p (id int, v text)",
        "CREATE SCHEMA s",
        "CREATE TABLE s.q (id int)",
    ] {
        run(&mut s, sql);
    }
    for (sql, want) in [
        (
            "EXPLAIN (COSTS OFF) SELECT * FROM p WHERE p.id = 1",
            &["Seq Scan on p", "  Filter: (id = 1)"][..],
        ),
        (
            "EXPLAIN (COSTS OFF) SELECT * FROM p x WHERE x.id = 1 AND v = 'a'",
            &[
                "Seq Scan on p x",
                "  Filter: ((id = 1) AND (v = 'a'::text))",
            ],
        ),
        (
            "EXPLAIN (COSTS OFF) SELECT * FROM s.q WHERE s.q.id = 1",
            &["Seq Scan on q", "  Filter: (id = 1)"],
        ),
        (
            "EXPLAIN (COSTS OFF) SELECT * FROM s.q WHERE q.id > 1",
            &["Seq Scan on q", "  Filter: (id > 1)"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    for sql in [
        "CREATE TABLE pt (k int) PARTITION BY LIST (k)",
        "CREATE TABLE pt_1 PARTITION OF pt FOR VALUES IN (1)",
        "CREATE TABLE pt_2 PARTITION OF pt FOR VALUES IN (2)",
    ] {
        run(&mut s, sql);
    }
    // a partition under its parent's Append reads by its own name alone
    assert_eq!(
        ok(
            &mut s,
            "EXPLAIN (COSTS OFF) SELECT * FROM pt WHERE pt.k > 0"
        ),
        [
            "Append",
            "  ->  Seq Scan on pt_1",
            "        Filter: (k > 0)",
            "  ->  Seq Scan on pt_2",
            "        Filter: (k > 0)"
        ]
    );
    let cte = ok(
        &mut s,
        "EXPLAIN (COSTS OFF) WITH c AS MATERIALIZED (SELECT * FROM p) SELECT * FROM c WHERE c.id = 1",
    );
    assert_eq!(cte[..2], ["CTE Scan on c", "  Filter: (id = 1)"]);
    run(&mut s, "CREATE INDEX p_id ON p (id)");
    let plan = ok(
        &mut s,
        "EXPLAIN (COSTS OFF) SELECT * FROM p WHERE p.id = 1 AND p.v = 'a'",
    );
    assert!(
        plan.iter().any(|l| l.trim() == "Index Cond: (id = 1)"),
        "{plan:?}"
    );
}
