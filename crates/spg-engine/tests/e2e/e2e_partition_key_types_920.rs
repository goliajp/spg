//! 9.2.0 — partition keys of numeric, uuid, boolean, float and char(n),
//! which SPG refused as not yet supported: rows route by the type's own
//! order and equality (1 and 1.0 are one value, `'ab'` and `'ab '` too), the
//! bounds read back as PostgreSQL 18.6 writes them, and a partitioned table
//! whose numeric column holds values of different scales in different
//! partitions reads back whole.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

fn refusal(e: &mut Engine, sql: &str) -> String {
    e.execute(sql).unwrap_err().to_string()
}

#[test]
fn rows_route_by_the_key_types_own_order() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE pn (n numeric, v text) PARTITION BY RANGE (n)",
        "CREATE TABLE pn1 PARTITION OF pn FOR VALUES FROM (0) TO (10.5)",
        "CREATE TABLE pn2 PARTITION OF pn FOR VALUES FROM (10.5) TO (100)",
        "INSERT INTO pn VALUES (1.5, 'a'), (10.50, 'b'), (99.9, 'c')",
        "CREATE TABLE pu (u uuid) PARTITION BY LIST (u)",
        "CREATE TABLE pu1 PARTITION OF pu FOR VALUES IN ('00000000-0000-0000-0000-000000000001')",
        "CREATE TABLE pu2 PARTITION OF pu DEFAULT",
        "INSERT INTO pu VALUES ('00000000-0000-0000-0000-000000000001'), \
         ('00000000-0000-0000-0000-000000000002')",
        "CREATE TABLE pb (b boolean) PARTITION BY LIST (b)",
        "CREATE TABLE pb1 PARTITION OF pb FOR VALUES IN (true)",
        "CREATE TABLE pf (f float8) PARTITION BY RANGE (f)",
        "CREATE TABLE pf1 PARTITION OF pf FOR VALUES FROM (MINVALUE) TO (0.5)",
        "CREATE TABLE pf2 PARTITION OF pf FOR VALUES FROM (0.5) TO (MAXVALUE)",
        "INSERT INTO pf VALUES (0.25), (0.75)",
        "CREATE TABLE pl (n numeric) PARTITION BY LIST (n)",
        "CREATE TABLE pl1 PARTITION OF pl FOR VALUES IN (1.0, 2)",
        "INSERT INTO pl VALUES (1.00), (2.0)",
        "CREATE TABLE pc (c char(3)) PARTITION BY LIST (c)",
        "CREATE TABLE pc1 PARTITION OF pc FOR VALUES IN ('ab')",
        "INSERT INTO pc VALUES ('ab'), ('ab ')",
        "CREATE TABLE pr (c char(2)) PARTITION BY RANGE (c)",
        "CREATE TABLE pr1 PARTITION OF pr FOR VALUES FROM ('a') TO ('m')",
        "INSERT INTO pr VALUES ('b'), ('l ')",
    ] {
        e.execute(sql).unwrap();
    }
    for (sql, want) in [
        (
            "SELECT tableoid::regclass, n, v FROM pn ORDER BY n",
            "pn1|1.5|a\npn2|10.50|b\npn2|99.9|c",
        ),
        ("SELECT v FROM pn WHERE n < 10.5", "a"),
        // an integer constant against numeric bounds keeps every partition it may need
        ("SELECT v FROM pn WHERE n < 11 ORDER BY v", "a\nb"),
        ("SELECT v FROM pn WHERE n >= 10 ORDER BY v", "b\nc"),
        ("SELECT tableoid::regclass FROM pu ORDER BY u", "pu1\npu2"),
        (
            "SELECT tableoid::regclass, f FROM pf ORDER BY f",
            "pf1|0.25\npf2|0.75",
        ),
        ("SELECT count(*) FROM pl1", "2"),
        ("SELECT count(*) FROM pc1", "2"),
        // a constant written unpadded finds the padded key
        ("SELECT count(*) FROM pc WHERE c = 'ab'", "2"),
        ("SELECT count(*) FROM pr1", "2"),
        (
            "SELECT string_agg(pg_get_expr(relpartbound, oid), ',' ORDER BY relname) FROM pg_class \
             WHERE relname IN ('pn1', 'pb1', 'pc1', 'pu1')",
            "FOR VALUES IN (true),FOR VALUES IN ('ab '),FOR VALUES FROM ('0') TO (10.5),\
             FOR VALUES IN ('00000000-0000-0000-0000-000000000001')",
        ),
        (
            "SELECT pg_get_partition_constraintdef('pn1'::regclass)",
            "((n IS NOT NULL) AND (n >= '0'::numeric) AND (n < 10.5))",
        ),
        (
            "SELECT pg_get_partition_constraintdef('pl1'::regclass)",
            "((n IS NOT NULL) AND (n = ANY (ARRAY[1.0, '2'::numeric])))",
        ),
        (
            "SELECT pg_get_partition_constraintdef('pc1'::regclass)",
            "((c IS NOT NULL) AND (c = 'ab '::character(3)))",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
    let overlap = refusal(&mut e, "CREATE TABLE pl2 PARTITION OF pl FOR VALUES IN (1)");
    assert!(
        overlap.contains("partition \"pl2\" would overlap partition \"pl1\""),
        "{overlap}"
    );
    let none = refusal(&mut e, "INSERT INTO pb VALUES (false)");
    assert!(
        none.contains("Partition key of the failing row contains (b) = (f)."),
        "{none}"
    );
}

/// The rows of every partition read through the parent, whatever scale each
/// numeric value carries: the parent's result had taken its column type from
/// the first row and refused a value of another scale.
#[test]
fn a_numeric_column_reads_back_across_partitions() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE pt (k int, n numeric) PARTITION BY RANGE (k)",
        "CREATE TABLE pt1 PARTITION OF pt FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE pt2 PARTITION OF pt FOR VALUES FROM (10) TO (20)",
        "INSERT INTO pt VALUES (1, 1.5), (11, 10.50), (12, 9.9)",
    ] {
        e.execute(sql).unwrap();
    }
    assert_eq!(
        run(&mut e, "SELECT n FROM pt ORDER BY n"),
        "1.5\n9.9\n10.50"
    );
}
