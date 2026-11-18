//! `ORDER BY v <-> q LIMIT k` reads an HNSW index whose operator class
//! orders by that distance. It never did: the planner took only SPG's bare
//! `[1,2]` literal, while a query vector is written `'[1,2]'` or
//! `'[1,2]'::vector`, so every query scanned. Once reached, the index has
//! to be as good as pgvector's: built with its own distance, with the
//! candidate widths pgvector defaults to, and searched as wide as
//! `hnsw.ef_search` says.

use spg_engine::{Engine, QueryResult};

fn ok(e: &mut Engine, sql: &str) {
    e.execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
}

fn ids(e: &mut Engine, sql: &str) -> String {
    match e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"))
    {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| spg_engine::eval::value_to_text(&r.values[0]))
            .collect::<Vec<_>>()
            .join(","),
        other => panic!("{sql}: {other:?}"),
    }
}

fn scans(e: &mut Engine, index: &str) -> String {
    ids(
        e,
        &format!("SELECT idx_scan FROM pg_stat_user_indexes WHERE indexrelname = '{index}'"),
    )
}

const Q: &str = "'[0.3,-0.2,0.8,0.1]'";

fn fixture() -> Engine {
    let mut e = Engine::new();
    ok(&mut e, "CREATE TABLE kv (id int PRIMARY KEY, v vector(4))");
    ok(
        &mut e,
        "INSERT INTO kv SELECT g, ('[' || sin(g * 1.1)::numeric(8,5) || ',' \
         || cos(g * 0.7)::numeric(8,5) || ',' || sin(g * 0.3)::numeric(8,5) || ',' \
         || cos(g * 1.9)::numeric(8,5) || ']')::vector FROM generate_series(1, 300) g",
    );
    e
}

/// The `k` nearest by `op`, ranked over every row rather than read off an
/// index: the projection-and-sort form no index path takes.
fn exact(e: &mut Engine, op: &str, k: usize) -> String {
    ids(
        e,
        &format!("SELECT id FROM (SELECT id, v {op} {Q} AS d FROM kv) s ORDER BY d, id LIMIT {k}"),
    )
}

#[test]
fn a_query_vector_written_as_text_reads_the_index() {
    let mut e = fixture();
    ok(
        &mut e,
        "CREATE INDEX kv_l2 ON kv USING hnsw (v vector_l2_ops)",
    );
    let want = exact(&mut e, "<->", 5);
    for (sql, n) in [
        (format!("SELECT id FROM kv ORDER BY v <-> {Q} LIMIT 5"), "1"),
        (
            format!("SELECT id FROM kv ORDER BY v <-> {Q}::vector LIMIT 5"),
            "2",
        ),
        (
            format!("SELECT id FROM kv ORDER BY {Q}::vector <-> v LIMIT 5"),
            "3",
        ),
    ] {
        assert_eq!(ids(&mut e, &sql), want, "{sql}");
        assert_eq!(scans(&mut e, "kv_l2"), n, "{sql}");
    }
}

#[test]
fn an_index_answers_only_the_distance_its_operator_class_orders_by() {
    let mut e = fixture();
    ok(
        &mut e,
        "CREATE INDEX kv_cos ON kv USING hnsw (v vector_cosine_ops)",
    );
    // an L2 query has no index for its distance, so it scans, as in PG
    let l2 = format!("SELECT id FROM kv ORDER BY v <-> {Q} LIMIT 5");
    assert_eq!(ids(&mut e, &l2), exact(&mut e, "<->", 5));
    assert_eq!(scans(&mut e, "kv_cos"), "0");
    let cos = format!("SELECT id FROM kv ORDER BY v <=> {Q} LIMIT 5");
    assert_eq!(ids(&mut e, &cos), exact(&mut e, "<=>", 5));
    assert_eq!(scans(&mut e, "kv_cos"), "1");
    ok(
        &mut e,
        "CREATE INDEX kv_ip ON kv USING hnsw (v vector_ip_ops)",
    );
    let ip = format!("SELECT id FROM kv ORDER BY v <#> {Q} LIMIT 5");
    assert_eq!(ids(&mut e, &ip), exact(&mut e, "<#>", 5));
    assert_eq!(
        (scans(&mut e, "kv_cos"), scans(&mut e, "kv_ip")),
        ("1".into(), "1".into())
    );
    // a class no distance operator orders by is never read
    ok(
        &mut e,
        "CREATE INDEX kv_l1 ON kv USING hnsw (v vector_l1_ops)",
    );
    ids(&mut e, &l2);
    assert_eq!(scans(&mut e, "kv_l1"), "0");
}

#[test]
fn a_query_of_another_dimension_fails_as_it_does_without_the_index() {
    let mut e = fixture();
    let sql = "SELECT id FROM kv ORDER BY v <-> '[1,2,3]' LIMIT 5";
    let unindexed = format!("{:?}", e.execute(sql).unwrap_err());
    ok(
        &mut e,
        "CREATE INDEX kv_l2 ON kv USING hnsw (v vector_l2_ops)",
    );
    assert_eq!(format!("{:?}", e.execute(sql).unwrap_err()), unindexed);
    assert_eq!(scans(&mut e, "kv_l2"), "0");
}

#[test]
fn the_search_is_as_wide_as_hnsw_ef_search_says() {
    // 2000 rows of 32 uniform coordinates: wide enough, the search finds
    // every true neighbour; as narrow as the answer, it misses some
    let mut e = Engine::new();
    ok(&mut e, "CREATE TABLE rv (id int PRIMARY KEY, v vector(32))");
    let mut seed: u64 = 7;
    let mut coord = || {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        #[allow(clippy::cast_precision_loss)]
        let u = (seed >> 40) as f64 / (1u64 << 24) as f64;
        format!("{:.4}", 2.0 * u - 1.0)
    };
    for chunk in 0..20 {
        let rows: Vec<String> = (1..=100)
            .map(|i| {
                let v: Vec<String> = (0..32).map(|_| coord()).collect();
                format!("({}, '[{}]')", chunk * 100 + i, v.join(","))
            })
            .collect();
        ok(&mut e, &format!("INSERT INTO rv VALUES {}", rows.join(",")));
    }
    let queries: Vec<String> = (0..30)
        .map(|_| {
            let q: Vec<String> = (0..32).map(|_| coord()).collect();
            format!("'[{}]'", q.join(","))
        })
        .collect();
    let set = |s: String| {
        s.split(',')
            .map(String::from)
            .collect::<std::collections::BTreeSet<_>>()
    };
    let exact: Vec<_> = queries
        .iter()
        .map(|q| {
            let sql = format!(
                "SELECT id FROM (SELECT id, v <-> {q} AS d FROM rv) s ORDER BY d, id LIMIT 10"
            );
            set(ids(&mut e, &sql))
        })
        .collect();
    ok(
        &mut e,
        "CREATE INDEX rv_l2 ON rv USING hnsw (v vector_l2_ops)",
    );
    let mut found = |e: &mut Engine| -> usize {
        queries
            .iter()
            .zip(&exact)
            .map(|(q, x)| {
                let got = set(ids(
                    e,
                    &format!("SELECT id FROM rv ORDER BY v <-> {q} LIMIT 10"),
                ));
                got.intersection(x).count()
            })
            .sum()
    };
    ok(&mut e, "SET hnsw.ef_search = 1000");
    assert_eq!(found(&mut e), 300);
    ok(&mut e, "SET hnsw.ef_search = 1");
    assert!(found(&mut e) < 300);
    assert_eq!(scans(&mut e, "rv_l2"), "60");
}

#[test]
fn a_rebuilt_index_keeps_its_distance_and_its_scan_count() {
    let mut e = fixture();
    ok(
        &mut e,
        "CREATE INDEX kv_cos ON kv USING hnsw (v vector_cosine_ops)",
    );
    let cos = format!("SELECT id FROM kv ORDER BY v <=> {Q} LIMIT 5");
    let want = exact(&mut e, "<=>", 5);
    assert_eq!(ids(&mut e, &cos), want);
    ok(&mut e, "ALTER INDEX kv_cos REBUILD");
    assert_eq!(ids(&mut e, &cos), want);
    ok(&mut e, "ALTER TABLE kv ADD COLUMN x int");
    ok(&mut e, "ALTER TABLE kv DROP COLUMN x");
    ok(&mut e, "VACUUM kv");
    assert_eq!(ids(&mut e, &cos), want);
    assert_eq!(scans(&mut e, "kv_cos"), "3");
}
