//! 9.2.0 — rows frozen through an index other than the primary key's, of
//! tables with a uuid, a composite or no primary key, are found by UPDATE,
//! DELETE and the key's check after the database is opened again, and after
//! its log is read back. The answers are PostgreSQL 18.6's for the same rows.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use spg_embedded::{Database, FreezerOptions, QueryResult};

const SETUP: &[&str] = &[
    "CREATE TABLE u (id uuid PRIMARY KEY, seq int, v int)",
    "CREATE INDEX u_seq ON u (seq)",
    "INSERT INTO u VALUES ('00000000-0000-0000-0000-000000000001', 5, 0), \
     ('00000000-0000-0000-0000-000000000002', 5, 0), \
     ('00000000-0000-0000-0000-000000000003', 6, 0)",
    "CREATE TABLE m (a int, b int, c int, PRIMARY KEY (a, b))",
    "CREATE INDEX m_b ON m (b)",
    "INSERT INTO m VALUES (1, 1, 5), (1, 2, 6), (2, 1, 7)",
    "CREATE TABLE n (k int, v text)",
    "CREATE INDEX n_k ON n (k)",
    "INSERT INTO n VALUES (1, 'a'), (2, 'b'), (3, 'c')",
];

/// Each statement and PostgreSQL's answer, in order.
const WRITES: &[(&str, &str)] = &[
    (
        "INSERT INTO u VALUES ('00000000-0000-0000-0000-000000000001', 9, 9)",
        "ERROR duplicate key",
    ),
    ("UPDATE u SET v = 1 WHERE seq = 5", "ok 2"),
    ("UPDATE u SET v = v + 1", "ok 3"),
    (
        "DELETE FROM u WHERE id = '00000000-0000-0000-0000-000000000002'",
        "ok 1",
    ),
    ("INSERT INTO m VALUES (1, 1, 9)", "ERROR duplicate key"),
    ("UPDATE m SET c = c + 1", "ok 3"),
    ("DELETE FROM m WHERE a = 1", "ok 2"),
    ("UPDATE n SET v = 'u'", "ok 3"),
    ("DELETE FROM n WHERE k < 3", "ok 2"),
];

const LEFT: &str = "1:2 3:1 / 2|1|8 / 3|u";

fn open(dir: &Path) -> Database {
    Database::open_path(dir.join("d.spgdb")).unwrap()
}

fn run(db: &mut Database, sql: &str) -> String {
    match db.execute(sql) {
        Ok(QueryResult::CommandOk { affected, .. }) => format!("ok {affected}"),
        Ok(QueryResult::Rows { rows, .. }) => {
            let cell = |v: &spg_storage::Value<'_>| spg_engine::eval::value_to_text(v);
            let row =
                |r: &spg_storage::Row<'_>| r.values.iter().map(cell).collect::<Vec<_>>().join("|");
            rows.iter().map(row).collect::<Vec<_>>().join(" ")
        }
        Ok(other) => format!("{other:?}"),
        Err(e) => format!("ERROR {e}"),
    }
}

fn state(db: &mut Database) -> String {
    let u = "SELECT string_agg(right(id::text, 1) || ':' || v, ' ' ORDER BY id) FROM u";
    let rest = [
        "SELECT * FROM m ORDER BY 1, 2",
        "SELECT * FROM n ORDER BY 1",
    ];
    let mut all = vec![run(db, u)];
    all.extend(rest.iter().map(|sql| run(db, sql)));
    all.join(" / ")
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_name().to_string_lossy().ends_with(".lock") {
            continue;
        }
        if entry.path().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

#[test]
fn writes_find_rows_frozen_through_any_index_after_a_reopen() {
    let root = tempfile::tempdir().unwrap();
    let (first, killed) = (root.path().join("a"), root.path().join("b"));
    std::fs::create_dir_all(&first).unwrap();
    {
        let mut db = open(&first);
        for sql in SETUP {
            db.execute(sql).unwrap();
        }
        for (table, index, n) in [("u", "u_seq", 1), ("u", "u_seq", 1), ("m", "m_b", 2)] {
            db.freeze_oldest_to_cold(table, index, n).unwrap();
        }
        db.freeze_oldest_to_cold("n", "n_k", 2).unwrap();
        db.checkpoint().unwrap();
    }
    let mut db = open(&first);
    for (sql, want) in WRITES {
        let got = run(&mut db, sql);
        match want.strip_prefix("ERROR ") {
            Some(message) => assert!(got.contains(message), "{sql}: {got}"),
            None => assert_eq!(&got, want, "{sql}"),
        }
    }
    assert_eq!(state(&mut db), LEFT);
    copy_tree(&first, &killed);
    drop(db);
    assert_eq!(state(&mut open(&killed)), LEFT, "from the log");
    assert_eq!(state(&mut open(&first)), LEFT, "from the snapshot");
}

/// The background freezer does not move rows while a transaction is open.
#[test]
fn the_background_freezer_waits_for_an_open_transaction() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE TABLE t (id int PRIMARY KEY, v text)")
        .unwrap();
    db.execute("INSERT INTO t SELECT g, 'x' FROM generate_series(1, 200) g")
        .unwrap();
    db.execute("BEGIN").unwrap();
    db.execute("UPDATE t SET v = 'y' WHERE id <= 100").unwrap();
    db.execute("DELETE FROM t WHERE id > 190").unwrap();
    let shared = Arc::new(Mutex::new(db));
    let opts = FreezerOptions {
        tick: Duration::from_millis(20),
        hot_tier_bytes: 256,
        batch_rows: 64,
        ..Default::default()
    };
    let handle = Database::spawn_background_freezer(Arc::clone(&shared), opts);
    std::thread::sleep(Duration::from_millis(300));
    let segments = shared
        .lock()
        .unwrap()
        .engine()
        .catalog()
        .cold_segment_count();
    assert_eq!(segments, 0);
    drop(handle);
    let mut db = shared.lock().unwrap();
    db.execute("COMMIT").unwrap();
    let count = "SELECT count(*), count(*) FILTER (WHERE v = 'y') FROM t";
    assert_eq!(run(&mut db, count), "190|100");
}
