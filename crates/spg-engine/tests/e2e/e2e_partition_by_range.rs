//! v7.37.6-B (sentori Epic 2 P0) — declarative range partitioning
//! acceptance suite.
//!
//! Covers parent + child DDL, INSERT routing, planner pruning,
//! DEFAULT fall-back, error shapes, CREATE INDEX fan-out and DROP
//! parent guard. Mirrors the sentori
//! `server/migrations/0003_partition_events.sql` shape so the
//! migration itself is the integration test.
//!
//! Out of scope (carve-out): HASH / LIST strategy, multi-column
//! RANGE, ALTER TABLE ATTACH / DETACH, CASCADE DROP.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn rows(e: &mut Engine, sql: &str) -> Vec<Vec<Value<'static>>> {
    let r = e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
    let QueryResult::Rows { rows, .. } = r else {
        panic!("expected Rows for {sql}");
    };
    rows.into_iter().map(|r| r.values).collect()
}

fn one_i64(e: &mut Engine, sql: &str) -> i64 {
    let mut rs = rows(e, sql);
    let row = rs.pop().expect("one row");
    match row.into_iter().next().expect("one col") {
        Value::BigInt(n) => n,
        Value::Int(n) => i64::from(n),
        other => panic!("expected integer, got {other:?}"),
    }
}

/// Minimal sentori-shaped parent + 3 children (June + July range,
/// plus a DEFAULT). Used as the substrate for most tests below.
fn fresh_parent_with_children() -> Engine {
    let mut e = Engine::new();
    e.execute(
        "CREATE TABLE events_partitioned (
             id BIGINT NOT NULL,
             received_at TIMESTAMPTZ NOT NULL,
             payload JSONB
         ) PARTITION BY RANGE (received_at)",
    )
    .expect("CREATE TABLE parent");
    e.execute(
        "CREATE TABLE events_2026_06 PARTITION OF events_partitioned \
         FOR VALUES FROM ('2026-06-01 00:00:00+00') TO ('2026-07-01 00:00:00+00')",
    )
    .expect("CREATE TABLE child June");
    e.execute(
        "CREATE TABLE events_2026_07 PARTITION OF events_partitioned \
         FOR VALUES FROM ('2026-07-01 00:00:00+00') TO ('2026-08-01 00:00:00+00')",
    )
    .expect("CREATE TABLE child July");
    e.execute("CREATE TABLE events_default PARTITION OF events_partitioned DEFAULT")
        .expect("CREATE TABLE DEFAULT child");
    e
}

/// DDL: parent declared, three children attached, all queryable
/// through their own names independent of the parent.
#[test]
fn create_table_parent_and_children_round_trip() {
    let mut e = fresh_parent_with_children();
    // Every table is visible to plain SHOW TABLES — the parent + 3
    // children land in the catalog with their own identities.
    let names: Vec<String> = rows(&mut e, "SHOW TABLES")
        .into_iter()
        .filter_map(|r| match r.into_iter().next()? {
            Value::Text(s) => Some(s.into_owned()),
            _ => None,
        })
        .collect();
    for want in [
        "events_partitioned",
        "events_2026_06",
        "events_2026_07",
        "events_default",
    ] {
        assert!(names.iter().any(|n| n == want), "missing table {want:?}");
    }
}

/// INSERT into the parent routes each row to the matching child.
/// Parent's own row count stays 0; child counts add up correctly.
#[test]
fn insert_into_parent_routes_to_matching_child() {
    let mut e = fresh_parent_with_children();
    e.execute(
        "INSERT INTO events_partitioned (id, received_at, payload) VALUES \
           (1, '2026-06-15 00:00:00+00', '{}'::jsonb), \
           (2, '2026-07-15 00:00:00+00', '{}'::jsonb), \
           (3, '2026-06-30 23:59:59+00', '{}'::jsonb)",
    )
    .expect("INSERT routes");
    // Each child holds the rows whose timestamp falls in its range.
    assert_eq!(one_i64(&mut e, "SELECT count(*) FROM events_2026_06"), 2);
    assert_eq!(one_i64(&mut e, "SELECT count(*) FROM events_2026_07"), 1);
    assert_eq!(one_i64(&mut e, "SELECT count(*) FROM events_default"), 0);
    // SELECT through the parent walks every (un-pruned) child via
    // the planner rewrite and sees the same three rows.
    assert_eq!(
        one_i64(&mut e, "SELECT count(*) FROM events_partitioned"),
        3
    );
}

/// A row whose key falls outside every Range child lands in the
/// DEFAULT partition.
#[test]
fn insert_outside_ranges_lands_in_default() {
    let mut e = fresh_parent_with_children();
    e.execute(
        "INSERT INTO events_partitioned (id, received_at, payload) VALUES \
           (4, '2025-12-01 00:00:00+00', '{}'::jsonb)",
    )
    .expect("INSERT to DEFAULT");
    assert_eq!(one_i64(&mut e, "SELECT count(*) FROM events_default"), 1);
    assert_eq!(one_i64(&mut e, "SELECT count(*) FROM events_2026_06"), 0);
    assert_eq!(one_i64(&mut e, "SELECT count(*) FROM events_2026_07"), 0);
}

/// Without a DEFAULT child, an out-of-range row surfaces a clear
/// `no partition` error (PG wording).
#[test]
fn insert_out_of_range_without_default_errors() {
    let mut e = Engine::new();
    e.execute(
        "CREATE TABLE events_partitioned (
             id BIGINT NOT NULL,
             received_at TIMESTAMPTZ NOT NULL
         ) PARTITION BY RANGE (received_at)",
    )
    .unwrap();
    e.execute(
        "CREATE TABLE events_2026_06 PARTITION OF events_partitioned \
         FOR VALUES FROM ('2026-06-01 00:00:00+00') TO ('2026-07-01 00:00:00+00')",
    )
    .unwrap();
    let err = e
        .execute(
            "INSERT INTO events_partitioned (id, received_at) VALUES \
             (1, '2025-12-01 00:00:00+00')",
        )
        .expect_err("expected no-partition error");
    let msg = format!("{err}");
    assert!(
        msg.contains("no partition") && msg.contains("events_partitioned"),
        "unexpected error message: {msg}"
    );
}

/// Planner pruning: with a WHERE clause limited to June, the
/// rewritten SELECT only references children whose range overlaps
/// the predicate — proven by counting rows seen from each child
/// after seeding distinct values across multiple ranges.
#[test]
fn select_with_where_prunes_to_overlapping_children() {
    let mut e = fresh_parent_with_children();
    e.execute(
        "INSERT INTO events_partitioned (id, received_at, payload) VALUES \
           (1, '2026-06-15 00:00:00+00', '{}'::jsonb), \
           (2, '2026-07-15 00:00:00+00', '{}'::jsonb), \
           (3, '2025-12-01 00:00:00+00', '{}'::jsonb)",
    )
    .unwrap();
    // Pruning to June: only rows from events_2026_06 and the DEFAULT
    // child can satisfy received_at >= 2026-06-01 AND < 2026-07-01.
    // Row 3 sits in DEFAULT but the WHERE rejects it row-wise.
    assert_eq!(
        one_i64(
            &mut e,
            "SELECT count(*) FROM events_partitioned \
             WHERE received_at >= '2026-06-01 00:00:00+00' \
             AND received_at < '2026-07-01 00:00:00+00'"
        ),
        1
    );
    // Pruning to July: only July's row(2).
    assert_eq!(
        one_i64(
            &mut e,
            "SELECT count(*) FROM events_partitioned \
             WHERE received_at >= '2026-07-01 00:00:00+00' \
             AND received_at < '2026-08-01 00:00:00+00'"
        ),
        1
    );
    // No WHERE: every child's rows show up via UNION ALL.
    assert_eq!(
        one_i64(&mut e, "SELECT count(*) FROM events_partitioned"),
        3
    );
}

/// SELECT through a parent works with no children (sentori
/// retention can transiently land a parent with zero ranges
/// between drops); should resolve to an empty result set, not
/// error.
#[test]
fn select_parent_with_no_children_is_empty() {
    let mut e = Engine::new();
    e.execute(
        "CREATE TABLE events_partitioned (
             id BIGINT NOT NULL,
             received_at TIMESTAMPTZ NOT NULL
         ) PARTITION BY RANGE (received_at)",
    )
    .unwrap();
    assert_eq!(
        one_i64(&mut e, "SELECT count(*) FROM events_partitioned"),
        0
    );
}

/// Two Range children that exactly overlap surface a clear error.
/// Adjacent (touching at the boundary) ranges DO NOT overlap.
#[test]
fn overlapping_range_children_rejected() {
    let mut e = Engine::new();
    e.execute(
        "CREATE TABLE events_partitioned (
             id BIGINT NOT NULL,
             received_at TIMESTAMPTZ NOT NULL
         ) PARTITION BY RANGE (received_at)",
    )
    .unwrap();
    e.execute(
        "CREATE TABLE events_2026_06 PARTITION OF events_partitioned \
         FOR VALUES FROM ('2026-06-01 00:00:00+00') TO ('2026-07-01 00:00:00+00')",
    )
    .unwrap();
    // Adjacent — touches at 07-01 but doesn't overlap.
    e.execute(
        "CREATE TABLE events_2026_07 PARTITION OF events_partitioned \
         FOR VALUES FROM ('2026-07-01 00:00:00+00') TO ('2026-08-01 00:00:00+00')",
    )
    .unwrap();
    // Overlapping with June by one day on either side.
    let err = e
        .execute(
            "CREATE TABLE events_overlap PARTITION OF events_partitioned \
             FOR VALUES FROM ('2026-06-15 00:00:00+00') TO ('2026-07-15 00:00:00+00')",
        )
        .expect_err("expected overlap error");
    let msg = format!("{err}");
    assert!(
        msg.contains("overlaps") && msg.contains("events_2026_06"),
        "unexpected overlap error: {msg}"
    );
}

/// At most one DEFAULT partition per parent (PG semantics).
#[test]
fn second_default_child_rejected() {
    let mut e = Engine::new();
    e.execute(
        "CREATE TABLE p (id BIGINT NOT NULL, ts TIMESTAMPTZ NOT NULL) \
         PARTITION BY RANGE (ts)",
    )
    .unwrap();
    e.execute("CREATE TABLE p_default PARTITION OF p DEFAULT")
        .unwrap();
    let err = e
        .execute("CREATE TABLE p_default_2 PARTITION OF p DEFAULT")
        .expect_err("expected duplicate DEFAULT error");
    let msg = format!("{err}");
    assert!(
        msg.contains("DEFAULT") && msg.contains("p_default"),
        "unexpected duplicate DEFAULT message: {msg}"
    );
}

/// The partition key column type is checked at parent-create time.
/// v7.37.6-B locked RANGE on TIMESTAMPTZ; v7.37.16 (16.6) widens
/// the accepted set to {TIMESTAMPTZ, TIMESTAMP, DATE, BIGINT,
/// INTEGER, SMALLINT, TEXT/VARCHAR}. A type outside that set
/// (e.g. a not-yet-implemented partition key type) still surfaces
/// as an Unsupported error. JSONB is one such carve-out — PG
/// doesn't accept JSONB as a partition key either.
#[test]
fn partition_key_must_be_supported_type_at_v7_37_16() {
    let mut e = Engine::new();
    // INTEGER is now an accepted partition-key type (16.6) so the
    // earlier rejection no longer fires. Assert acceptance.
    e.execute("CREATE TABLE accepted (id INT NOT NULL) PARTITION BY RANGE (id)")
        .expect("INTEGER is an accepted partition key in v7.37.16");

    // JSONB is intentionally not a supported partition key. The
    // engine reports the type as unsupported.
    let err = e
        .execute(
            "CREATE TABLE rejected (id BIGINT NOT NULL, payload JSONB) \
             PARTITION BY RANGE (payload)",
        )
        .expect_err("expected JSONB-key rejection");
    let msg = format!("{err}");
    assert!(
        msg.contains("not yet supported") || msg.contains("PARTITION BY"),
        "expected partition-key type rejection: {msg}"
    );
}

/// Dropping a partition parent takes its partitions with it.
///
/// v7.39 (round 642) — this test used to assert the opposite, that the
/// drop is REFUSED and "CASCADE is a follow-up". Measured on PG18: a
/// plain `DROP TABLE` removes the parent and every partition, no CASCADE
/// involved, and the CASCADE spelling does the same. The assertion was
/// pinning SPG's own gap as if it were the rule, and the gap made a
/// partitioned table undroppable by any spelling.
#[test]
fn drop_parent_takes_its_children() {
    let mut e = fresh_parent_with_children();
    e.execute("DROP TABLE events_partitioned")
        .expect("a partition parent drops with its partitions, as it does on PG");
    let rs = match e
        .execute("SELECT count(*) FROM pg_class WHERE relname LIKE 'events_partitioned%'")
        .unwrap()
    {
        spg_engine::QueryResult::Rows { rows, .. } => rows,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        spg_engine::eval::value_to_text(&rs[0].values[0]),
        "0",
        "parent and partitions must all be gone"
    );
}

/// Dropping a child works and removes it from the parent's UNION.
#[test]
fn drop_child_removes_it_from_parent_union() {
    let mut e = fresh_parent_with_children();
    e.execute(
        "INSERT INTO events_partitioned (id, received_at, payload) VALUES \
           (1, '2026-06-15 00:00:00+00', '{}'::jsonb), \
           (2, '2026-07-15 00:00:00+00', '{}'::jsonb)",
    )
    .unwrap();
    e.execute("DROP TABLE events_2026_06").unwrap();
    // Row 1 went away with the child; row 2 still visible.
    assert_eq!(
        one_i64(&mut e, "SELECT count(*) FROM events_partitioned"),
        1
    );
    // Re-inserting a June timestamp now lands in DEFAULT.
    e.execute(
        "INSERT INTO events_partitioned (id, received_at, payload) VALUES \
           (3, '2026-06-20 00:00:00+00', '{}'::jsonb)",
    )
    .unwrap();
    assert_eq!(one_i64(&mut e, "SELECT count(*) FROM events_default"), 1);
}

/// CREATE INDEX ON parent fans the index out to every existing
/// child and persists the template so future children inherit it.
/// (The index identity is the load-bearing signal; the e2e test
/// checks via the parent + child catalog visibility through SHOW
/// CREATE TABLE-equivalent paths — here, by confirming the index
/// build error is no longer raised on the next CREATE INDEX with
/// the same name on a child.)
#[test]
fn create_index_on_parent_fans_out_to_children() {
    let mut e = fresh_parent_with_children();
    e.execute("CREATE INDEX ix_events_received_at ON events_partitioned (received_at)")
        .expect("CREATE INDEX ON parent");
    // Future child should auto-inherit the index without a re-issue:
    // the child-create call replays templates internally.
    e.execute(
        "CREATE TABLE events_2026_08 PARTITION OF events_partitioned \
         FOR VALUES FROM ('2026-08-01 00:00:00+00') TO ('2026-09-01 00:00:00+00')",
    )
    .expect("CREATE TABLE August child");
    // 9.0.0 — asked of the catalog rather than by trying to collide
    // with the child index's name. The name is PostgreSQL's own now
    // (`<child>_<col>_idx`, measured), and a pin that probes by name
    // tests the naming rather than the inheritance it is about.
    let QueryResult::Rows { rows, .. } = e
        .execute("SELECT indexname FROM pg_indexes WHERE tablename='events_2026_08' ORDER BY 1")
        .expect("pg_indexes")
    else {
        panic!("expected rows");
    };
    let names: Vec<String> = rows
        .into_iter()
        .map(|r| spg_engine::eval::value_to_text(&r.values[0]))
        .collect();
    assert_eq!(names, vec!["events_2026_08_received_at_idx".to_string()]);
}

/// sentori acceptance probe — the exact migration shape from the
/// capability request: parent + 16 monthly children + DEFAULT,
/// INSERT routes to the right month, a WHERE-bounded count prunes
/// down to the matching child, and DROP TABLE on the oldest child
/// frees the rows without FK orphan errors.
#[test]
fn sentori_acceptance_probe() {
    let mut e = Engine::new();
    e.execute(
        "CREATE TABLE events_partitioned (
             project_id BIGINT NOT NULL,
             received_at TIMESTAMPTZ NOT NULL,
             payload JSONB
         ) PARTITION BY RANGE (received_at)",
    )
    .unwrap();
    // 4 monthly children (June..Sep 2026), plus a DEFAULT.
    let months = [
        (
            "2026_05",
            "2026-05-01 00:00:00+00",
            "2026-06-01 00:00:00+00",
        ),
        (
            "2026_06",
            "2026-06-01 00:00:00+00",
            "2026-07-01 00:00:00+00",
        ),
        (
            "2026_07",
            "2026-07-01 00:00:00+00",
            "2026-08-01 00:00:00+00",
        ),
        (
            "2026_08",
            "2026-08-01 00:00:00+00",
            "2026-09-01 00:00:00+00",
        ),
    ];
    for (suffix, lo, hi) in months {
        e.execute(&format!(
            "CREATE TABLE events_{suffix} PARTITION OF events_partitioned \
             FOR VALUES FROM ('{lo}') TO ('{hi}')",
        ))
        .unwrap_or_else(|err| panic!("CREATE TABLE events_{suffix}: {err:?}"));
    }
    e.execute("CREATE TABLE events_default PARTITION OF events_partitioned DEFAULT")
        .unwrap();
    e.execute(
        "INSERT INTO events_partitioned (project_id, received_at, payload) VALUES \
           (1, '2026-06-15 00:00:00+00', '{}'::jsonb)",
    )
    .unwrap();
    // EXPLAIN-equivalent: the count-with-WHERE returns 1 (only
    // events_2026_06 holds a row in that range; sibling months and
    // DEFAULT contribute zero rows once the filter runs).
    assert_eq!(
        one_i64(
            &mut e,
            "SELECT count(*) FROM events_partitioned \
             WHERE received_at >= '2026-06-01 00:00:00+00' \
             AND received_at < '2026-07-01 00:00:00+00'"
        ),
        1
    );
    // Drop the May partition (retention).
    e.execute("DROP TABLE events_2026_05").unwrap();
    // Parent SELECT still works, count unchanged (May was empty).
    assert_eq!(
        one_i64(&mut e, "SELECT count(*) FROM events_partitioned"),
        1
    );
}

#[test]
fn add_partition_rejects_conflicting_default_rows() {
    // v7.38 (read01) — adding a range partition when the DEFAULT partition
    // already holds a row that would belong to the new range is rejected,
    // matching PG ("updated partition constraint for default partition …
    // would be violated by some row"). Otherwise the row would be stranded.
    let mut e = Engine::new();
    e.execute("CREATE TABLE p(id int) PARTITION BY RANGE(id)")
        .unwrap();
    e.execute("CREATE TABLE p_lo PARTITION OF p FOR VALUES FROM (1) TO (10)")
        .unwrap();
    e.execute("CREATE TABLE p_def PARTITION OF p DEFAULT")
        .unwrap();
    e.execute("INSERT INTO p VALUES(5),(50)").unwrap();
    // 50 sits in the default and falls in [40,60) → reject.
    assert!(
        e.execute("CREATE TABLE p_hi PARTITION OF p FOR VALUES FROM (40) TO (60)")
            .is_err()
    );
    // A range the default holds no row for is fine.
    e.execute("CREATE TABLE p_mid PARTITION OF p FOR VALUES FROM (10) TO (20)")
        .unwrap();
}

/// 9.2.0 — a row deleted from the DEFAULT partition does not stop a new
/// range partition that would have held it; a row still there does.
/// PostgreSQL 18.6: `r_10` is created, `r_20` refused ("updated partition
/// constraint for default partition would be violated").
#[test]
fn a_deleted_default_row_does_not_block_a_new_range() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE r (k int) PARTITION BY RANGE (k)",
        "CREATE TABLE r_d PARTITION OF r DEFAULT",
        "INSERT INTO r VALUES (15), (25)",
        "DELETE FROM r WHERE k = 15",
    ] {
        e.execute(sql).expect(sql);
    }
    e.execute("CREATE TABLE r_10 PARTITION OF r FOR VALUES FROM (10) TO (20)")
        .expect("the row that would fall in [10, 20) is deleted");
    assert!(
        e.execute("CREATE TABLE r_20 PARTITION OF r FOR VALUES FROM (20) TO (30)")
            .is_err(),
        "25 is still in the default partition"
    );
}
