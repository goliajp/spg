//! 9.2.0 — a predicate that a statement's parameters make constant folds
//! once the parameters are in place.
//!
//! sentori's ingest opens with `SELECT … WHERE project_id = '…' AND
//! fingerprint = 'fp' || $1 FOR UPDATE` over `UNIQUE (project_id,
//! fingerprint)`. Constants fold at Parse (r1042), when `'fp' || $1` still
//! holds a placeholder, and nowhere after Bind: the executor saw a
//! concatenation where the seek wants a value, and scanned the table,
//! evaluating the predicate on every row (0.28 ms against PostgreSQL's
//! 0.07 for that statement on 200 issues, growing with the table).
//!
//! Counted rather than timed, and its own target because the counters are
//! process-global (see `composite_eq_probe_903.rs`).

use spg_engine::Engine;
use spg_storage::Value;
use std::sync::atomic::Ordering::Relaxed;

#[test]
fn a_parameter_made_constant_reaches_the_composite_seek() {
    let counted = {
        let before = spg_engine::MULTI_EQ_PROBES.load(Relaxed);
        let mut probe = Engine::new();
        probe
            .execute("CREATE TABLE w (a int, b int, PRIMARY KEY (a, b))")
            .unwrap();
        probe.execute("INSERT INTO w VALUES (1, 1)").unwrap();
        let _ = probe
            .execute("SELECT * FROM w WHERE a = 1 AND b = 1")
            .unwrap();
        spg_engine::MULTI_EQ_PROBES.load(Relaxed) > before
    };
    if !counted {
        eprintln!(
            "9.2.0 counters gate: perf-counters is OFF, nothing asserted \
             (the gate runner passes --features perf-counters)"
        );
        return;
    }

    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE issues (id int PRIMARY KEY, project_id int, fingerprint text, \
         UNIQUE (project_id, fingerprint))",
        "INSERT INTO issues SELECT g, 1, 'fp' || g FROM generate_series(1, 3000) g",
    ] {
        e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x:?}"));
    }
    let stmt = e
        .prepare("SELECT id FROM issues WHERE project_id = 1 AND fingerprint = 'fp' || $1")
        .unwrap();
    let before = spg_engine::MULTI_EQ_PROBES.load(Relaxed);
    let spg_engine::QueryResult::Rows { rows, .. } =
        e.execute_prepared(stmt, &[Value::text("777")]).unwrap()
    else {
        panic!("rows");
    };
    assert_eq!(rows.len(), 1, "the row is still found");
    assert_eq!(rows[0].values[0], Value::Int(777));
    assert!(
        spg_engine::MULTI_EQ_PROBES.load(Relaxed) > before,
        "the composite index answered it, rather than the seek becoming a scan"
    );
}
