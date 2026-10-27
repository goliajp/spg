//! v7.20 P2 — WAL group-commit e2e.
//!
//! Covers the three contracts:
//!
//! * Concurrency win: N concurrent INSERTs through AsyncDatabase
//!   complete in far fewer than N × fsync-cost — the leader
//!   flushes for the whole batch. (Asserted as wall-clock bound,
//!   generous to avoid CI flake.)
//! * Durability unchanged: every Ok-returned INSERT is on disk —
//!   reopen replays all of them.
//! * Ordering: replayed WAL preserves commit order (LSNs strictly
//!   monotonic in the chunk stream).

#![allow(unsafe_code)]

use spg_embedded_tokio::AsyncDatabase;

/// v7.40.11 — the three tests in this file run CONCURRENTLY, and
/// `WAL_FSYNC_COUNT` is a PROCESS-global counter.
///
/// `concurrent_writes_share_fsync` measures it as a delta across its own
/// window, so every fsync the other two tests performed inside that
/// window was counted as one of its own — and both of them also do 64
/// concurrent inserts. It read 2 on this machine and 66, 67 and 76 on a
/// two-core CI runner, against a bound of 64, and reported it as "each
/// write paid for its own, so group-commit is not batching at all"
/// while the engine was batching perfectly.
///
/// The concurrency is new: v7.40.11 removed `--test-threads=1` from the
/// workspace test job after measuring that the hazard it named (e2e
/// tests on fixed ports) was gone. This was a SECOND hazard behind the
/// same flag, and nothing named it. The first commit to go red under it
/// changed one shell script, which is what made it obvious that the
/// cause was not in the diff.
///
/// A file-local lock is enough: every other test binary is its own
/// process, and this restores the measurement without putting the
/// workspace back on one thread.
static WAL_COUNTER: std::sync::LazyLock<tokio::sync::Mutex<()>> =
    std::sync::LazyLock::new(|| tokio::sync::Mutex::new(()));

/// The commit delay these tests run with, in µs. Writers meet at the
/// commit point only while the leader waits longer than an INSERT takes,
/// and a debug build's INSERT outlasts the default 150 µs: 64 writers cost
/// 60 to 64 fsyncs there (14 to 17 in a release build), so whether they
/// batched said more about the build than the engine. At 20 ms they cost 2.
const COMMIT_DELAY_US: &str = "20000";

/// Set the delay before this process opens a database; the engine reads
/// it once. Called under `WAL_COUNTER`, so no other test thread reads the
/// environment meanwhile.
fn hold_commits_together() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    // SAFETY: see above — the tests in this binary are serialised by
    // `WAL_COUNTER` and none has opened a database yet
    ONCE.call_once(|| unsafe { std::env::set_var("SPG_COMMIT_DELAY_US", COMMIT_DELAY_US) });
}

fn unique_dir(name: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let p = std::env::temp_dir()
        .join("spg-tests")
        .join(format!("spg-gc-{}-{name}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&p).unwrap();
    p
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn concurrent_writes_share_fsync() {
    // See `WAL_COUNTER`: these three share a process-global counter.
    let _serialised = WAL_COUNTER.lock().await;
    hold_commits_together();
    let dir = unique_dir("share");
    let db_path = dir.join("gc.db");
    let db = AsyncDatabase::open_path(&db_path).await.unwrap();
    db.execute("CREATE TABLE t (id INT NOT NULL)")
        .await
        .unwrap();

    // 64 concurrent single-row INSERTs. Batching them is the whole
    // point, and what batching MEANS is that they share fsyncs: under
    // v7.19 each write cost one, so 64 writes cost 64.
    //
    // Counted rather than timed. This used to assert "under 128 ms,
    // since serial would be ~256" — a stand-in that answers the machine
    // instead of the engine, failing on a busy box that batches
    // perfectly and passing on a fast disk that batches nothing.
    //
    // v7.38.2 — and they are held at a barrier until all N are ready.
    // Without it the writers arrive at the commit path in whatever
    // order the runtime happened to schedule them, so the batch size
    // measured is the BOX's parallelism, not the engine's batching: a
    // two-core CI runner batched them in pairs and reported exactly
    // 32 fsyncs for 64 writes, tripping `< N/2` by a single fsync on a
    // docs-only commit. The barrier makes "they were concurrent" a
    // property of the test rather than a hope about the scheduler.
    const N: usize = 64;
    let fsyncs0 = spg_embedded::WAL_FSYNC_COUNT.load(std::sync::atomic::Ordering::Relaxed);
    let gate = std::sync::Arc::new(tokio::sync::Barrier::new(N));
    let mut tasks = Vec::with_capacity(N);
    for i in 0..N {
        let db = db.clone();
        let gate = gate.clone();
        tasks.push(tokio::spawn(async move {
            gate.wait().await;
            db.execute(&format!("INSERT INTO t VALUES ({i})"))
                .await
                .unwrap();
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }

    // All rows visible.
    let rows = db.query("SELECT COUNT(*) FROM t").await.unwrap();
    let count = match &rows[0][0] {
        spg_embedded_tokio::Value::Int(n) => i64::from(*n),
        spg_embedded_tokio::Value::BigInt(n) => *n,
        other => panic!("{other:?}"),
    };
    assert_eq!(count, N as i64);

    let fsyncs = spg_embedded::WAL_FSYNC_COUNT.load(std::sync::atomic::Ordering::Relaxed) - fsyncs0;
    // Printed on every run, not only on failure: a count that is
    // drifting toward the bound is the warning this test can give
    // before it starts costing anyone a red CI.
    eprintln!("group-commit: {N} concurrent INSERTs cost {fsyncs} WAL fsyncs");
    // With the leader holding its batch open for `COMMIT_DELAY_US`, the
    // writers meet at the commit point whatever the machine, so they
    // share fsyncs: 2 for these 64, measured on a debug build. Each write
    // paying its own (v7.19, or the write lock held across the fsync)
    // scores 64 or more.
    assert!(
        fsyncs <= N as u64 / 4,
        "{N} concurrent INSERTs cost {fsyncs} WAL fsyncs — writers held at the \
         commit point did not share them"
    );
    drop(db);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn durability_survives_reopen() {
    // See `WAL_COUNTER`: these three share a process-global counter.
    let _serialised = WAL_COUNTER.lock().await;
    hold_commits_together();
    let dir = unique_dir("dura");
    let db_path = dir.join("gc.db");
    {
        let db = AsyncDatabase::open_path(&db_path).await.unwrap();
        db.execute("CREATE TABLE t (id INT NOT NULL)")
            .await
            .unwrap();
        let mut tasks = Vec::new();
        for i in 0..32 {
            let db = db.clone();
            tasks.push(tokio::spawn(async move {
                db.execute(&format!("INSERT INTO t VALUES ({i})"))
                    .await
                    .unwrap();
            }));
        }
        for t in tasks {
            t.await.unwrap();
        }
        // Drop runs the final checkpoint + releases the lock.
    }
    let db = AsyncDatabase::open_path(&db_path).await.unwrap();
    let rows = db.query("SELECT COUNT(*) FROM t").await.unwrap();
    let count = match &rows[0][0] {
        spg_embedded_tokio::Value::Int(n) => i64::from(*n),
        spg_embedded_tokio::Value::BigInt(n) => *n,
        other => panic!("{other:?}"),
    };
    assert_eq!(count, 32, "every Ok-ed INSERT must survive reopen");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wal_lsns_stay_monotonic_under_concurrency() {
    // See `WAL_COUNTER`: these three share a process-global counter.
    let _serialised = WAL_COUNTER.lock().await;
    hold_commits_together();
    use spg_embedded::parse_wal_records;
    let dir = unique_dir("order");
    let db_path = dir.join("gc.db");
    let db = AsyncDatabase::open_path(&db_path).await.unwrap();
    db.execute("CREATE TABLE t (id INT NOT NULL)")
        .await
        .unwrap();
    let mut tasks = Vec::new();
    for i in 0..32 {
        let db = db.clone();
        tasks.push(tokio::spawn(async move {
            db.execute(&format!("INSERT INTO t VALUES ({i})"))
                .await
                .unwrap();
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }

    // Concat chunks in sorted order; SQL-record LSNs must be
    // strictly increasing (same invariant verify-pitr checks).
    let wal_dir = dir.join("gc.db.wal");
    let mut chunks: Vec<_> = std::fs::read_dir(&wal_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("wal"))
        .collect();
    chunks.sort();
    let mut all = Vec::new();
    for c in chunks {
        all.extend_from_slice(&std::fs::read(&c).unwrap());
    }
    let recs = parse_wal_records(&all).unwrap();
    let lsns: Vec<u64> = recs
        .iter()
        .filter(|r| r.type_byte == 0x10)
        .filter_map(|r| r.commit_lsn)
        .collect();
    assert_ne!(lsns.len(), 0);
    for w in lsns.windows(2) {
        assert!(w[0] < w[1], "LSNs must be strictly increasing: {lsns:?}");
    }
    drop(db);
}
