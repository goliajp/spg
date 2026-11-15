//! 9.2.0 — RANGE partitioning on several key columns, and HASH partitions
//! of mixed moduli.
//!
//! `PARTITION BY RANGE (a, b)` kept only `a`, and `FOR VALUES FROM (1, 1)
//! TO (1, 10)` was a syntax error. HASH children all had to share one
//! modulus. Every expected value below is PostgreSQL 18.6's.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn run(e: &mut Engine, sql: &str) {
    e.execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
}

/// The SQLSTATE and the message, as a client receives them.
fn refused(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            format!("{code} {msg}")
        }
        Ok(_) => panic!("{sql}: accepted what PostgreSQL refuses"),
    }
}

fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    let QueryResult::Rows { rows, .. } = e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"))
    else {
        panic!("expected rows for {sql}");
    };
    rows.into_iter()
        .map(|r| {
            let cells: Vec<String> = (r.values.iter())
                .map(|v| match v {
                    Value::Null => String::from("NULL"),
                    Value::Text(s) => s.to_string(),
                    other => spg_engine::eval::value_to_text(other),
                })
                .collect();
            cells.join("|")
        })
        .collect()
}

fn scanned(e: &mut Engine, query: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in rows(e, &format!("EXPLAIN (COSTS OFF) {query}")) {
        if let Some(rest) = line
            .trim_start_matches(['-', '>', ' '])
            .strip_prefix("Seq Scan on ")
        {
            out.push(rest.split(' ').next().unwrap_or_default().to_string());
        }
    }
    out
}

fn two_column_table(e: &mut Engine) {
    for sql in [
        "CREATE TABLE m (a int, b int, v text) PARTITION BY RANGE (a, b)",
        "CREATE TABLE m1 PARTITION OF m FOR VALUES FROM (1, 1) TO (1, 10)",
        "CREATE TABLE m2 PARTITION OF m FOR VALUES FROM (1, 10) TO (2, 5)",
        "CREATE TABLE m3 PARTITION OF m FOR VALUES FROM (2, 5) TO (3, MINVALUE)",
    ] {
        run(e, sql);
    }
}

#[test]
fn rows_route_by_every_key_column() {
    let mut e = Engine::new();
    two_column_table(&mut e);
    run(
        &mut e,
        "INSERT INTO m VALUES (1, 1, 'x'), (1, 9, 'y'), (1, 10, 'z'), (1, 100, 'w'), \
         (2, 4, 'q'), (2, 5, 'r'), (2, 999, 's')",
    );
    assert_eq!(
        rows(
            &mut e,
            "SELECT tableoid::regclass, a, b, v FROM m ORDER BY a, b"
        ),
        [
            "m1|1|1|x",
            "m1|1|9|y",
            "m2|1|10|z",
            "m2|1|100|w",
            "m2|2|4|q",
            "m3|2|5|r",
            "m3|2|999|s"
        ]
    );
    assert_eq!(
        rows(&mut e, "SELECT v FROM m WHERE a = 1 AND b >= 10 ORDER BY v"),
        ["w", "z"]
    );
    for (sql, detail) in [
        ("INSERT INTO m VALUES (3, 0, 'bad')", "(a, b) = (3, 0)"),
        ("INSERT INTO m VALUES (0, 5, 'bad')", "(a, b) = (0, 5)"),
        ("INSERT INTO m VALUES (NULL, 1, 'n')", "(a, b) = (null, 1)"),
        ("INSERT INTO m (a, v) VALUES (1, 'n')", "(a, b) = (1, null)"),
    ] {
        assert_eq!(
            refused(&mut e, sql),
            format!(
                "23514 no partition of relation \"m\" found for row DETAIL: Partition key of \
                 the failing row contains {detail}."
            )
        );
    }
    // a NULL key goes to the DEFAULT partition, where one exists
    run(&mut e, "CREATE TABLE md PARTITION OF m DEFAULT");
    run(
        &mut e,
        "INSERT INTO m VALUES (NULL, 1, 'n1'), (1, NULL, 'n2'), (3, 0, 'd')",
    );
    assert_eq!(
        rows(
            &mut e,
            "SELECT tableoid::regclass, v FROM m WHERE v LIKE 'n%' OR v = 'd' ORDER BY v"
        ),
        ["md|d", "md|n1", "md|n2"]
    );
    assert_eq!(
        refused(
            &mut e,
            "CREATE TABLE m4 PARTITION OF m FOR VALUES FROM (3, MINVALUE) TO (4, 0)"
        ),
        "23514 updated partition constraint for default partition \"md\" would be violated by \
         some row"
    );
    run(&mut e, "DELETE FROM md WHERE a = 3");
    run(
        &mut e,
        "CREATE TABLE m4 PARTITION OF m FOR VALUES FROM (3, MINVALUE) TO (4, 0)",
    );
}

#[test]
fn a_row_written_straight_into_a_partition_must_fit_its_bound() {
    let mut e = Engine::new();
    two_column_table(&mut e);
    run(&mut e, "CREATE TABLE md PARTITION OF m DEFAULT");
    for (sql, rel, row) in [
        ("INSERT INTO m1 VALUES (1, 10, 'bad')", "m1", "1, 10, bad"),
        (
            "INSERT INTO m1 VALUES (NULL, 1, 'bad')",
            "m1",
            "null, 1, bad",
        ),
        ("INSERT INTO md VALUES (1, 2, 'bad')", "md", "1, 2, bad"),
    ] {
        assert_eq!(
            refused(&mut e, sql),
            format!(
                "23514 new row for relation \"{rel}\" violates partition constraint DETAIL: \
                 Failing row contains ({row})."
            )
        );
    }
    run(&mut e, "INSERT INTO md VALUES (NULL, 2, 'okd')");
    run(&mut e, "INSERT INTO m VALUES (1, 1, 'x'), (2, 5, 'z')");
    // an UPDATE through the parent moves the row; one on the partition may not
    run(&mut e, "UPDATE m SET b = 20 WHERE v = 'x'");
    run(&mut e, "UPDATE m SET a = 7 WHERE v = 'z'");
    assert_eq!(
        rows(
            &mut e,
            "SELECT tableoid::regclass, a, b, v FROM m ORDER BY v"
        ),
        ["md|NULL|2|okd", "m2|1|20|x", "md|7|5|z"]
    );
    run(&mut e, "INSERT INTO m VALUES (1, 3, 'y')");
    assert_eq!(
        refused(&mut e, "UPDATE m1 SET b = 20"),
        "23514 new row for relation \"m1\" violates partition constraint DETAIL: Failing row \
         contains (1, 20, y)."
    );
}

#[test]
fn a_bound_is_refused_as_postgresql_refuses_it() {
    let mut e = Engine::new();
    two_column_table(&mut e);
    for (sql, want) in [
        (
            "CREATE TABLE x PARTITION OF m FOR VALUES FROM (1) TO (2)",
            "42P16 FROM must specify exactly one value per partitioning column",
        ),
        (
            "CREATE TABLE x PARTITION OF m FOR VALUES FROM (1, 1) TO (1, 2, 3)",
            "42P16 TO must specify exactly one value per partitioning column",
        ),
        (
            "CREATE TABLE x PARTITION OF m FOR VALUES FROM (MINVALUE, 1) TO (2, 3)",
            "42804 every bound following MINVALUE must also be MINVALUE",
        ),
        (
            "CREATE TABLE x PARTITION OF m FOR VALUES FROM (5, 1) TO (MAXVALUE, 1)",
            "42804 every bound following MAXVALUE must also be MAXVALUE",
        ),
        (
            "CREATE TABLE x PARTITION OF m FOR VALUES FROM (1, 10) TO (NULL, 2)",
            "42P17 cannot specify NULL in range bound",
        ),
        (
            "CREATE TABLE x PARTITION OF m FOR VALUES FROM (7, 3) TO (6, 3)",
            "42P17 empty range bound specified for partition \"x\" DETAIL: Specified lower \
             bound (7, 3) is greater than or equal to upper bound (6, 3).",
        ),
        (
            "CREATE TABLE x PARTITION OF m FOR VALUES FROM (1, 5) TO (1, 20)",
            "42P17 partition \"x\" would overlap partition \"m1\"",
        ),
        (
            "CREATE TABLE x PARTITION OF m FOR VALUES FROM (0, 0) TO (1, 2)",
            "42P17 partition \"x\" would overlap partition \"m1\"",
        ),
        (
            "CREATE TABLE x PARTITION OF m FOR VALUES FROM (1, 10) TO (1, 20)",
            "42P17 partition \"x\" would overlap partition \"m2\"",
        ),
        (
            "CREATE TABLE x PARTITION OF m FOR VALUES IN (1)",
            "42P16 invalid bound specification for a range partition",
        ),
        (
            "CREATE TABLE x PARTITION OF m FOR VALUES WITH (MODULUS 2, REMAINDER 0)",
            "42P16 invalid bound specification for a range partition",
        ),
        (
            "CREATE TABLE x PARTITION OF m FOR VALUES FROM (a, 1) TO (2, 2)",
            "0A000 cannot use column reference in partition bound expression",
        ),
    ] {
        assert_eq!(refused(&mut e, sql), want, "{sql}");
    }
    // a taken name is refused before the bound is looked at
    assert_eq!(
        refused(
            &mut e,
            "CREATE TABLE m1 PARTITION OF m FOR VALUES FROM (1, 5) TO (1, 20)"
        ),
        "42P07 relation \"m1\" already exists"
    );
    // adjacent ranges and an expression for a value are fine
    run(
        &mut e,
        "CREATE TABLE m0 PARTITION OF m FOR VALUES FROM (0, 1 + 1) TO (1, 1)",
    );
    run(&mut e, "CREATE TABLE md PARTITION OF m DEFAULT");
    assert_eq!(
        refused(&mut e, "CREATE TABLE md2 PARTITION OF m DEFAULT"),
        "42P17 partition \"md2\" conflicts with existing default partition \"md\""
    );
    assert_eq!(
        rows(
            &mut e,
            "SELECT partdefid::regclass FROM pg_partitioned_table WHERE partrelid = 'm'::regclass"
        ),
        ["md"]
    );
    run(&mut e, "CREATE TABLE loose (a int, b int, v text)");
    run(&mut e, "INSERT INTO loose VALUES (9, 9, 'x')");
    assert_eq!(
        refused(
            &mut e,
            "ALTER TABLE m ATTACH PARTITION loose FOR VALUES FROM (5, 0) TO (6, 0)"
        ),
        "23514 partition constraint of relation \"loose\" is violated by some row"
    );
    assert_eq!(
        refused(
            &mut e,
            "ALTER TABLE m ATTACH PARTITION m1 FOR VALUES FROM (5, 0) TO (6, 0)"
        ),
        "42809 \"m1\" is already a partition"
    );
}

#[test]
fn bounds_print_as_postgresql_prints_them() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE t1 (i int, b bigint, s smallint) PARTITION BY RANGE (i, b, s)",
        "CREATE TABLE t1a PARTITION OF t1 FOR VALUES FROM (-5, -6, -7) TO (5, 6, 7)",
        "CREATE TABLE t1b PARTITION OF t1 FOR VALUES FROM (5, 6, 7) TO (MAXVALUE, MAXVALUE, MAXVALUE)",
        "CREATE TABLE t2 (d date, t text) PARTITION BY RANGE (d, t)",
        "CREATE TABLE t2a PARTITION OF t2 FOR VALUES FROM ('2020-01-01', 'a') TO ('2020-01-01', 'b''c')",
    ] {
        run(&mut e, sql);
    }
    assert_eq!(
        rows(
            &mut e,
            "SELECT relname, pg_get_expr(relpartbound, oid) FROM pg_class \
             WHERE relname IN ('t1a', 't1b', 't2a') ORDER BY 1"
        ),
        [
            "t1a|FOR VALUES FROM ('-5', '-6', '-7') TO (5, '6', '7')",
            "t1b|FOR VALUES FROM (5, '6', '7') TO (MAXVALUE, MAXVALUE, MAXVALUE)",
            "t2a|FOR VALUES FROM ('2020-01-01', 'a') TO ('2020-01-01', 'b''c')",
        ]
    );
    assert_eq!(
        rows(
            &mut e,
            "SELECT pg_get_partkeydef('t1'::regclass), partnatts, partattrs::text \
             FROM pg_partitioned_table WHERE partrelid = 't1'::regclass"
        ),
        ["RANGE (i, b, s)|3|1 2 3"]
    );
    assert_eq!(
        rows(
            &mut e,
            "SELECT pg_get_partition_constraintdef('t1a'::regclass)"
        ),
        [
            "((i IS NOT NULL) AND (b IS NOT NULL) AND (s IS NOT NULL) AND ((i > '-5'::integer) \
             OR ((i = '-5'::integer) AND (b > '-6'::bigint)) OR ((i = '-5'::integer) AND \
             (b = '-6'::bigint) AND (s >= '-7'::smallint))) AND ((i < 5) OR ((i = 5) AND \
             (b < '6'::bigint)) OR ((i = 5) AND (b = '6'::bigint) AND (s < '7'::smallint))))"
        ]
    );
}

#[test]
fn explain_scans_only_the_partitions_a_where_leaves() {
    let mut e = Engine::new();
    two_column_table(&mut e);
    run(
        &mut e,
        "CREATE TABLE m4 PARTITION OF m FOR VALUES FROM (3, MINVALUE) TO (4, 0)",
    );
    run(&mut e, "CREATE TABLE md PARTITION OF m DEFAULT");
    for (where_, want) in [
        ("a = 1", &["m1", "m2", "md"][..]),
        ("a = 1 AND b = 50", &["m2"]),
        ("a = 1 AND b < 5", &["m1", "md"]),
        ("a = 2", &["m2", "m3", "md"]),
        ("a < 2", &["m1", "m2", "md"]),
        ("a > 2", &["m3", "m4", "md"]),
        ("b = 3", &["m1", "m2", "m3", "m4", "md"]),
        ("a = 2 AND b >= 5", &["m3"]),
        ("a >= 2 AND b >= 5", &["m3", "m4", "md"]),
        ("a IS NULL", &["md"]),
        ("a = 1 AND b IS NULL", &["md"]),
        ("a = 3 AND b = 1", &["m4"]),
        ("a = 1 OR a = 3", &["m1", "m2", "m4", "md"]),
        ("a IN (1, 3)", &["m1", "m2", "m4", "md"]),
        ("a = 1 AND b BETWEEN 2 AND 12", &["m1", "m2"]),
        ("a >= 3", &["m3", "m4", "md"]),
        ("a IN (1, NULL)", &["m1", "m2", "md"]),
        ("a = 1 AND b > 10 AND b < 3", &[]),
    ] {
        assert_eq!(
            scanned(&mut e, &format!("SELECT * FROM m WHERE {where_}")),
            want,
            "{where_}"
        );
    }
}

#[test]
fn hash_moduli_may_mix_when_each_divides_the_next() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE h (a int, v text) PARTITION BY HASH (a)",
        "CREATE TABLE h0 PARTITION OF h FOR VALUES WITH (MODULUS 2, REMAINDER 0)",
        "CREATE TABLE h1 PARTITION OF h FOR VALUES WITH (MODULUS 4, REMAINDER 1)",
        "CREATE TABLE h3 PARTITION OF h FOR VALUES WITH (MODULUS 8, REMAINDER 3)",
        "CREATE TABLE h7 PARTITION OF h FOR VALUES WITH (MODULUS 8, REMAINDER 7)",
    ] {
        run(&mut e, sql);
    }
    for (sql, want) in [
        (
            "CREATE TABLE x PARTITION OF h FOR VALUES WITH (MODULUS 3, REMAINDER 0)",
            "42P17 every hash partition modulus must be a factor of the next larger modulus \
             DETAIL: The new modulus 3 is not divisible by 2, the modulus of existing partition \
             \"h0\".",
        ),
        (
            "CREATE TABLE x PARTITION OF h FOR VALUES WITH (MODULUS 8, REMAINDER 0)",
            "42P17 partition \"x\" would overlap partition \"h0\"",
        ),
        (
            "CREATE TABLE x PARTITION OF h FOR VALUES WITH (MODULUS 2, REMAINDER 1)",
            "42P17 partition \"x\" would overlap partition \"h1\"",
        ),
        (
            "CREATE TABLE x PARTITION OF h FOR VALUES WITH (MODULUS 16, REMAINDER 11)",
            "42P17 partition \"x\" would overlap partition \"h3\"",
        ),
        (
            "CREATE TABLE x PARTITION OF h FOR VALUES WITH (MODULUS 0, REMAINDER 0)",
            "42P16 modulus for hash partition must be an integer value greater than zero",
        ),
        (
            "CREATE TABLE x PARTITION OF h FOR VALUES WITH (MODULUS 2, REMAINDER 2)",
            "42P16 remainder for hash partition must be less than modulus",
        ),
        (
            "CREATE TABLE x PARTITION OF h DEFAULT",
            "42P16 a hash-partitioned table may not have a default partition",
        ),
    ] {
        assert_eq!(refused(&mut e, sql), want, "{sql}");
    }
    run(
        &mut e,
        "INSERT INTO h SELECT g, 'v' || g FROM generate_series(1, 40) g",
    );
    assert_eq!(
        rows(
            &mut e,
            "SELECT tableoid::regclass, count(*) FROM h GROUP BY 1 ORDER BY 1"
        ),
        ["h0|17", "h1|13", "h3|5", "h7|5"]
    );
    assert_eq!(
        refused(&mut e, "INSERT INTO h1 VALUES (2, 'bad')"),
        "23514 new row for relation \"h1\" violates partition constraint DETAIL: Failing row \
         contains (2, bad)."
    );
    assert_eq!(scanned(&mut e, "SELECT * FROM h WHERE a = 7"), ["h7"]);
}
