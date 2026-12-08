//! 9.2.0 — RANGE partitions on several key columns over the wire: the
//! value PostgreSQL's error points at, and bounds that survive a restart
//! (WAL replay) and a checkpoint. Expected values are PostgreSQL 18.6's.

use std::io::Write;
use std::net::TcpStream;

use crate::e2e_drop_column_920::{across_restarts, start};
use crate::e2e_table_locks_920::{msg, ok, unique_dir};

/// An error's SQLSTATE, message, DETAIL and position, as the client gets them.
fn refusal(s: &mut TcpStream, sql: &str) -> (String, String, String, Option<usize>) {
    let mut b = sql.as_bytes().to_vec();
    b.push(0);
    let mut out = vec![b'Q'];
    out.extend_from_slice(&((b.len() + 4) as u32).to_be_bytes());
    out.extend_from_slice(&b);
    s.write_all(&out).unwrap();
    let mut got = None;
    loop {
        let (ty, body) = msg(s);
        match ty {
            b'E' => {
                let (mut c, mut m, mut d, mut p) =
                    (String::new(), String::new(), String::new(), None);
                for field in body.split(|b| *b == 0) {
                    let value = || String::from_utf8_lossy(&field[1..]).into_owned();
                    match field.first() {
                        Some(b'C') => c = value(),
                        Some(b'M') => m = value(),
                        Some(b'D') => d = value(),
                        Some(b'P') => p = value().parse().ok(),
                        _ => {}
                    }
                }
                got = Some((c, m, d, p));
            }
            b'Z' => {
                return got.unwrap_or_else(|| panic!("{sql}: accepted what PostgreSQL refuses"));
            }
            _ => {}
        }
    }
}

/// The 1-based position of the `nth` (from 0) occurrence of `what` in `sql`.
fn at(sql: &str, what: &str, nth: usize) -> Option<usize> {
    sql.match_indices(what).nth(nth).map(|(i, _)| i + 1)
}

#[test]
fn errors_point_at_the_value_postgresql_points_at() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE m (a int, b int, v text) PARTITION BY RANGE (a, b)",
        "CREATE TABLE m1 PARTITION OF m FOR VALUES FROM (1, 1) TO (1, 10)",
        "CREATE TABLE m2 PARTITION OF m FOR VALUES FROM (1, 10) TO (2, 5)",
        "CREATE TABLE md PARTITION OF m DEFAULT",
        "CREATE TABLE h (a int) PARTITION BY HASH (a)",
        "CREATE TABLE h0 PARTITION OF h FOR VALUES WITH (MODULUS 2, REMAINDER 0)",
        "CREATE TABLE l (a int) PARTITION BY LIST (a)",
        "CREATE TABLE l1 PARTITION OF l FOR VALUES IN (1, 2)",
    ] {
        ok(&mut s, sql);
    }
    let overlap = |w: &str| format!("partition \"x\" would overlap partition \"{w}\"");
    let empty = "empty range bound specified for partition \"x\"";
    let cases: [(&str, &str, String, &str, Option<(&str, usize)>); 10] = [
        (
            "CREATE TABLE x PARTITION OF m FOR VALUES FROM (1, 5) TO (1, 20)",
            "42P17",
            overlap("m1"),
            "",
            Some(("5", 0)),
        ),
        (
            "CREATE TABLE x PARTITION OF m FOR VALUES FROM (0, 0) TO (1, 2)",
            "42P17",
            overlap("m1"),
            "",
            Some(("2", 0)),
        ),
        (
            "CREATE TABLE x PARTITION OF m FOR VALUES FROM (1, 1) TO (1, 2)",
            "42P17",
            overlap("m1"),
            "",
            Some(("1", 0)),
        ),
        (
            "CREATE TABLE x PARTITION OF m FOR VALUES FROM (7, 3) TO (6, 3)",
            "42P17",
            empty.into(),
            "Specified lower bound (7, 3) is greater than or equal to upper bound (6, 3).",
            Some(("7", 0)),
        ),
        (
            "CREATE TABLE x PARTITION OF m FOR VALUES FROM (8, 3) TO (8, 3)",
            "42P17",
            empty.into(),
            "Specified lower bound (8, 3) is greater than or equal to upper bound (8, 3).",
            Some(("3", 0)),
        ),
        (
            "CREATE TABLE x PARTITION OF m FOR VALUES FROM (MINVALUE, 4) TO (2, 3)",
            "42804",
            "every bound following MINVALUE must also be MINVALUE".into(),
            "",
            Some(("4", 0)),
        ),
        (
            "CREATE TABLE x PARTITION OF m FOR VALUES IN (1)",
            "42P16",
            "invalid bound specification for a range partition".into(),
            "",
            Some(("IN", 0)),
        ),
        (
            "CREATE TABLE x PARTITION OF m DEFAULT",
            "42P17",
            "partition \"x\" conflicts with existing default partition \"md\"".into(),
            "",
            Some(("DEFAULT", 0)),
        ),
        (
            "CREATE TABLE x PARTITION OF h FOR VALUES WITH (MODULUS 4, REMAINDER 2)",
            "42P17",
            overlap("h0"),
            "",
            Some(("WITH", 0)),
        ),
        (
            "CREATE TABLE x PARTITION OF l FOR VALUES IN (3, 2)",
            "42P17",
            overlap("l1"),
            "",
            Some(("2", 0)),
        ),
    ];
    for (sql, code, message, detail, point) in cases {
        let want = (
            code.to_string(),
            message,
            detail.to_string(),
            point.and_then(|(w, n)| at(sql, w, n)),
        );
        assert_eq!(refusal(&mut s, sql), want, "{sql}");
    }
    // these PostgreSQL points nowhere
    for (sql, code, message, detail) in [
        (
            "CREATE TABLE x PARTITION OF m FOR VALUES FROM (1) TO (2)",
            "42P16",
            "FROM must specify exactly one value per partitioning column",
            "",
        ),
        (
            "CREATE TABLE x PARTITION OF m FOR VALUES FROM (1, NULL) TO (2, 2)",
            "42P17",
            "cannot specify NULL in range bound",
            "",
        ),
        (
            "CREATE TABLE x PARTITION OF h FOR VALUES WITH (MODULUS 3, REMAINDER 0)",
            "42P17",
            "every hash partition modulus must be a factor of the next larger modulus",
            "The new modulus 3 is not divisible by 2, the modulus of existing partition \"h0\".",
        ),
        (
            "INSERT INTO m1 VALUES (1, 10, 'bad')",
            "23514",
            "new row for relation \"m1\" violates partition constraint",
            "Failing row contains (1, 10, bad).",
        ),
    ] {
        let want = (
            code.to_string(),
            message.to_string(),
            detail.to_string(),
            None,
        );
        assert_eq!(refusal(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "DROP TABLE md");
    assert_eq!(
        refusal(&mut s, "INSERT INTO m VALUES (1, NULL, 'n')"),
        (
            "23514".to_string(),
            "no partition of relation \"m\" found for row".to_string(),
            "Partition key of the failing row contains (a, b) = (1, null).".to_string(),
            None
        )
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn bounds_and_rows_survive_a_restart() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE r (a int, t text, d date) PARTITION BY RANGE (a, t, d)",
        "CREATE TABLE r1 PARTITION OF r FOR VALUES FROM (1, 'a', MINVALUE) TO (1, 'm', '2020-01-01')",
        "CREATE TABLE r2 PARTITION OF r FOR VALUES FROM (1, 'm', '2020-01-01') TO (MAXVALUE, MAXVALUE, MAXVALUE)",
        "CREATE TABLE rx (a int, t text, d date)",
        "INSERT INTO rx VALUES (0, 'z', '2020-01-01')",
        "ALTER TABLE r ATTACH PARTITION rx FOR VALUES FROM (MINVALUE, MINVALUE, MINVALUE) TO (1, 'a', MINVALUE)",
        "INSERT INTO r VALUES (1, 'b', '1999-01-01'), (1, 'm', '2020-01-01'), (5, 'a', '2000-01-01')",
        "CREATE TABLE s (a int, b int) PARTITION BY RANGE (a)",
        "CREATE TABLE s1 PARTITION OF s FOR VALUES FROM (MINVALUE) TO (-5)",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        for (sql, want) in [
            (
                "SELECT relname, pg_get_expr(relpartbound, oid) FROM pg_class \
                 WHERE relname IN ('r1', 'r2', 'rx', 's1') ORDER BY 1",
                vec![
                    "r1|FOR VALUES FROM (1, 'a', MINVALUE) TO (1, 'm', '2020-01-01')",
                    "r2|FOR VALUES FROM (1, 'm', '2020-01-01') TO (MAXVALUE, MAXVALUE, MAXVALUE)",
                    "rx|FOR VALUES FROM (MINVALUE, MINVALUE, MINVALUE) TO (1, 'a', MINVALUE)",
                    "s1|FOR VALUES FROM (MINVALUE) TO ('-5')",
                ],
            ),
            (
                "SELECT tableoid::regclass, a, t, d FROM r ORDER BY a, t",
                vec![
                    "rx|0|z|2020-01-01",
                    "r1|1|b|1999-01-01",
                    "r2|1|m|2020-01-01",
                    "r2|5|a|2000-01-01",
                ],
            ),
            (
                "SELECT pg_get_partkeydef('r'::regclass), partnatts, partattrs::text \
                 FROM pg_partitioned_table WHERE partrelid = 'r'::regclass",
                vec!["RANGE (a, t, d)|3|1 2 3"],
            ),
            (
                "SELECT pg_get_partition_constraintdef('r1'::regclass)",
                vec![
                    "((a IS NOT NULL) AND (t IS NOT NULL) AND (d IS NOT NULL) AND (a = 1) AND \
                     (t >= 'a'::text) AND ((t < 'm'::text) OR ((t = 'm'::text) AND \
                     (d < '2020-01-01'::date))))",
                ],
            ),
        ] {
            assert_eq!(ok(s, sql), want, "{sql}");
        }
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A bound on an unbounded `bpchar` or `varchar` key is labelled with the
/// bare type, which reads back; a length of 0 does not.
#[test]
fn an_unbounded_string_key_labels_its_bounds_with_the_bare_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE pb (k bpchar) PARTITION BY LIST (k)",
        "CREATE TABLE pb1 PARTITION OF pb FOR VALUES IN ('a')",
        "CREATE TABLE pv (k varchar) PARTITION BY RANGE (k)",
        "CREATE TABLE pv1 PARTITION OF pv FOR VALUES FROM ('a') TO ('m')",
    ] {
        ok(&mut s, sql);
    }
    let def = |s: &mut TcpStream, t: &str| {
        let sql = format!("SELECT pg_get_partition_constraintdef('{t}'::regclass)");
        ok(s, &sql).join(",")
    };
    assert_eq!(
        def(&mut s, "pb1"),
        "((k IS NOT NULL) AND (k = 'a'::bpchar))"
    );
    assert_eq!(
        def(&mut s, "pv1"),
        "((k IS NOT NULL) AND ((k)::text >= 'a'::character varying) AND \
         ((k)::text < 'm'::character varying))"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
