//! 9.2.0 — a timestamptz partition's bound and partition constraint are
//! shown in the session's time zone and DateStyle, as PostgreSQL 18.6
//! shows them (`pg_get_expr(relpartbound, oid)`, psql's `\d+`): SPG wrote
//! them in UTC whatever the session's zone. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_timestamptz_bound_is_shown_in_the_sessions_zone() {
    let mut e = Engine::new();
    for sql in [
        "SET timezone = 'Asia/Tokyo'",
        "CREATE TABLE pt (t timestamptz) PARTITION BY RANGE (t)",
        "CREATE TABLE pt1 PARTITION OF pt FOR VALUES FROM ('2024-01-02 00:00:00+09') TO ('2024-02-01 00:00:00+09')",
        "CREATE TABLE pt2 PARTITION OF pt FOR VALUES FROM (MINVALUE) TO ('2024-01-02 00:00:00+09')",
        "CREATE TABLE pl (t timestamptz) PARTITION BY LIST (t)",
        "CREATE TABLE pl1 PARTITION OF pl FOR VALUES IN ('2024-01-02 00:00:00+09', '2024-03-01 12:30:00.5+00')",
        "CREATE TABLE pt3 PARTITION OF pt DEFAULT",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    let bounds = "SELECT relname, pg_get_expr(relpartbound, oid) FROM pg_class \
                  WHERE relname IN ('pt1', 'pt2', 'pl1') ORDER BY 1";
    let constraint = |rel: &str| {
        format!("SELECT pg_get_partition_constraintdef(oid) FROM pg_class WHERE relname = '{rel}'")
    };
    for (sql, want) in [
        (
            bounds.to_string(),
            "pl1|FOR VALUES IN ('2024-01-02 00:00:00+09', '2024-03-01 21:30:00.5+09')\n\
             pt1|FOR VALUES FROM ('2024-01-02 00:00:00+09') TO ('2024-02-01 00:00:00+09')\n\
             pt2|FOR VALUES FROM (MINVALUE) TO ('2024-01-02 00:00:00+09')",
        ),
        (
            constraint("pt3"),
            "(NOT ((t IS NOT NULL) AND ((t < '2024-01-02 00:00:00+09'::timestamp with time zone) OR \
             ((t >= '2024-01-02 00:00:00+09'::timestamp with time zone) AND \
             (t < '2024-02-01 00:00:00+09'::timestamp with time zone)))))",
        ),
        ("SET timezone = 'America/New_York'".into(), ""),
        (
            "SELECT pg_get_expr(relpartbound, oid) FROM pg_class WHERE relname = 'pl1'".into(),
            "FOR VALUES IN ('2024-01-01 10:00:00-05', '2024-03-01 07:30:00.5-05')",
        ),
        ("SET timezone = 'Asia/Kolkata'".into(), ""),
        ("SET datestyle = 'SQL, DMY'".into(), ""),
        (
            "SELECT pg_get_expr(relpartbound, oid) FROM pg_class WHERE relname = 'pt1'".into(),
            "FOR VALUES FROM ('01/01/2024 20:30:00 IST') TO ('31/01/2024 20:30:00 IST')",
        ),
        (
            constraint("pl1"),
            "((t IS NOT NULL) AND (t = ANY (ARRAY['01/01/2024 20:30:00 IST'::timestamp with time zone, \
             '01/03/2024 18:00:00.5 IST'::timestamp with time zone])))",
        ),
    ] {
        assert_eq!(run(&mut e, &sql), want, "{sql}");
    }
}

/// The DETAIL of an empty range and of a row no partition takes writes a
/// timestamptz the same way.
#[test]
fn a_partition_errors_detail_is_in_the_sessions_zone() {
    let mut e = Engine::new();
    for sql in [
        "SET timezone = 'Asia/Tokyo'",
        "CREATE TABLE pt (t timestamptz, k int) PARTITION BY RANGE (t)",
        "CREATE TABLE pt1 PARTITION OF pt FOR VALUES FROM ('2024-01-02 00:00:00+09') TO ('2024-02-01 00:00:00+09')",
        "CREATE TABLE pr (t timestamptz, k int) PARTITION BY RANGE (t, k)",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    for (sql, want) in [
        (
            "CREATE TABLE pt9 PARTITION OF pt FOR VALUES FROM ('2024-03-01 00:00:00+09') TO ('2024-02-01 00:00:00+09')",
            "ERROR:  42P17: empty range bound specified for partition \"pt9\"\n\
             DETAIL:  Specified lower bound ('2024-03-01 00:00:00+09') is greater than or equal to \
             upper bound ('2024-02-01 00:00:00+09').",
        ),
        (
            "INSERT INTO pt VALUES ('2025-01-01 00:00:00+09', 1)",
            "ERROR:  23514: no partition of relation \"pt\" found for row\n\
             DETAIL:  Partition key of the failing row contains (t) = (2025-01-01 00:00:00+09).",
        ),
        ("SET datestyle = 'SQL, DMY'", ""),
        (
            "CREATE TABLE pr1 PARTITION OF pr FOR VALUES FROM ('2024-03-01 00:00:00+09', 1) TO ('2024-03-01 00:00:00+09', 0)",
            "ERROR:  42P17: empty range bound specified for partition \"pr1\"\n\
             DETAIL:  Specified lower bound ('01/03/2024 00:00:00 JST', 1) is greater than or equal to \
             upper bound ('01/03/2024 00:00:00 JST', 0).",
        ),
        (
            "INSERT INTO pr VALUES ('2025-01-01 00:00:00+09', 1)",
            "ERROR:  23514: no partition of relation \"pr\" found for row\n\
             DETAIL:  Partition key of the failing row contains (t, k) = (01/01/2025 00:00:00 JST, 1).",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
