//! v6.10.5 — `spg wal-lint` dry-run apply.
//!
//! Validates that a captured (snapshot, WAL) pair survives a
//! dry-run replay through the engine *before* it ever reaches
//! a live server. Two scenarios:
//!
//!   1. Clean pair → `OK <n>` on stdout, exit 0.
//!   2. Schema-incompatible WAL (catalog snapshot has no
//!      mention of the table the WAL inserts into) → `FAIL …`
//!      on stderr, exit 1.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use spg_engine::Engine;
use spg_storage::Catalog;

fn unique_tmpdir(label: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let p = std::env::temp_dir()
        .join("spg-tests")
        .join(format!("spg-e2e-wal-lint-{label}-{nanos}"));
    std::fs::create_dir_all(&p).unwrap();
    p
}

/// Build a clean (snapshot, WAL) pair via the engine directly,
/// then encode the WAL records into the v3 byte stream
/// `replay_wal_bytes` expects.
fn build_pair(dir: &std::path::Path, populate_table: bool) -> (PathBuf, PathBuf) {
    let mut engine = Engine::new();
    if populate_table {
        engine.execute("CREATE TABLE t (id INT NOT NULL)").unwrap();
    }
    let snapshot = engine.snapshot();
    let db = dir.join("spg.db");
    std::fs::write(&db, &snapshot).unwrap();
    // Manually craft v3 auto-commit records. The on-disk format
    // for one record is:
    //   [u32 LE (len | 0xC000_0000)] [u32 LE crc] [u8 type=0x01] [sql bytes]
    let wal = dir.join("wal.log");
    let mut wal_bytes = Vec::new();
    let sqls = ["INSERT INTO t VALUES (1)", "INSERT INTO t VALUES (2)"];
    for sql in sqls {
        let payload = sql.as_bytes();
        let mut crc_buf = Vec::with_capacity(1 + payload.len());
        crc_buf.push(0x01);
        crc_buf.extend_from_slice(payload);
        let crc = spg_crypto::crc32::crc32(&crc_buf);
        let header = ((payload.len() as u32) | 0x8000_0000 | 0x4000_0000).to_le_bytes();
        wal_bytes.extend_from_slice(&header);
        wal_bytes.extend_from_slice(&crc.to_le_bytes());
        wal_bytes.push(0x01);
        wal_bytes.extend_from_slice(payload);
    }
    std::fs::write(&wal, &wal_bytes).unwrap();
    (db, wal)
}

fn run_wal_lint(wal: &std::path::Path, db: &std::path::Path) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_spg"))
        .arg("wal-lint")
        .arg(wal)
        .arg("--against-schema")
        .arg(db)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("spawn spg");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    (out.status.code().unwrap_or(-1), stdout, stderr)
}

#[test]
fn wal_lint_passes_clean_pair() {
    let dir = unique_tmpdir("ok");
    let (db, wal) = build_pair(&dir, true);
    let (code, stdout, stderr) = run_wal_lint(&wal, &db);
    assert_eq!(code, 0, "clean pair: stderr={stderr}");
    assert!(
        stdout.starts_with("OK 2"),
        "expected `OK 2` on stdout, got {stdout:?}"
    );
}

#[test]
fn wal_lint_fails_on_schema_mismatch() {
    let dir = unique_tmpdir("mismatch");
    // Snapshot has no `t` table; WAL inserts into `t` → reject.
    let (db, wal) = build_pair(&dir, false);
    let (code, _stdout, stderr) = run_wal_lint(&wal, &db);
    assert_ne!(code, 0, "schema mismatch must fail");
    assert!(
        stderr.starts_with("FAIL"),
        "expected `FAIL …` on stderr, got {stderr:?}"
    );
}

#[test]
fn wal_lint_usage_error_on_missing_args() {
    let out = Command::new(env!("CARGO_BIN_EXE_spg"))
        .arg("wal-lint")
        .stderr(Stdio::piped())
        .output()
        .expect("spawn spg");
    assert_ne!(out.status.code().unwrap_or(-1), 0);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("usage:"),
        "expected usage hint on stderr, got {stderr:?}"
    );
}

#[test]
fn wal_lint_can_validate_a_real_engine_snapshot() {
    // Bonus sanity: build the snapshot via the same engine the
    // server would, write empty WAL, and lint passes.
    let dir = unique_tmpdir("empty-wal");
    let mut engine = Engine::new();
    engine.execute("CREATE TABLE t (id INT NOT NULL)").unwrap();
    let snapshot = engine.snapshot();
    let db = dir.join("spg.db");
    let mut f = std::fs::File::create(&db).unwrap();
    f.write_all(&snapshot).unwrap();
    let wal = dir.join("wal.log");
    std::fs::write(&wal, b"").unwrap();
    let (code, stdout, stderr) = run_wal_lint(&wal, &db);
    assert_eq!(code, 0, "empty WAL must lint clean: stderr={stderr}");
    assert!(stdout.starts_with("OK 0"));
    // Bonus: catalog deserialise round-trips at this version.
    let _ = Catalog::deserialize(&snapshot).expect("v12 deserialise");
}

/// One v3 record: `[len | 0xC000_0000][crc(type || payload)][type][payload]`.
fn v3(tag: u8, payload: &[u8]) -> Vec<u8> {
    let mut crc_buf = vec![tag];
    crc_buf.extend_from_slice(payload);
    let mut out = ((payload.len() as u32) | 0xC000_0000)
        .to_le_bytes()
        .to_vec();
    out.extend_from_slice(&spg_crypto::crc32::crc32(&crc_buf).to_le_bytes());
    out.push(tag);
    out.extend_from_slice(payload);
    out
}

fn schema_with_t(dir: &std::path::Path) -> PathBuf {
    let mut engine = Engine::new();
    engine.execute("CREATE TABLE t (id INT NOT NULL)").unwrap();
    let db = dir.join("spg.db");
    std::fs::write(&db, engine.snapshot()).unwrap();
    db
}

/// A log as 9.0.4–9.1.x servers write it: each statement preceded by the
/// clock and random readings it drew from (type 0x05), and a MySQL
/// session's statements in their own record (type 0x04). Both were
/// refused as unknown types, so `wal-lint` and `revert` could not read any
/// log a server had written since 9.0.4.
#[test]
fn wal_lint_reads_the_records_a_904_server_writes() {
    let dir = unique_tmpdir("904");
    let db = schema_with_t(&dir);
    let mut wal = Vec::new();
    wal.extend(v3(0x05, &[0u8; 16]));
    wal.extend(v3(0x01, b"INSERT INTO t VALUES (1)"));
    wal.extend(v3(0x05, &[0u8; 16]));
    let mut mysql = vec![0x00];
    mysql.extend_from_slice(b"INSERT INTO t VALUES (2)");
    wal.extend(v3(0x04, &mysql));
    let path = dir.join("wal.log");
    std::fs::write(&path, &wal).unwrap();
    let (code, stdout, stderr) = run_wal_lint(&path, &db);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(
        stdout.split_whitespace().nth(1),
        Some("2"),
        "got {stdout:?}"
    );
}

/// A 9.2.0 server writes zeros ahead of its records; the log ends where
/// they begin.
#[test]
fn wal_lint_stops_at_the_zeros_after_the_records() {
    let dir = unique_tmpdir("zeros");
    let db = schema_with_t(&dir);
    let mut wal = v3(0x01, b"INSERT INTO t VALUES (1)");
    wal.extend(std::iter::repeat_n(0u8, 4096));
    let path = dir.join("wal.log");
    std::fs::write(&path, &wal).unwrap();
    let (code, stdout, stderr) = run_wal_lint(&path, &db);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(
        stdout.split_whitespace().nth(1),
        Some("1"),
        "got {stdout:?}"
    );
}

/// A 9.2.0 log names each statement's session; applying it in file order
/// on one session is not what the server did, so the tool says so and
/// names the replay that reads sessions.
#[test]
fn wal_lint_refuses_a_log_that_names_sessions() {
    let dir = unique_tmpdir("sessions");
    let db = schema_with_t(&dir);
    let mut wal = v3(0x07, &[1, 0, 0, 0, 0]);
    wal.extend(v3(0x01, b"INSERT INTO t VALUES (1)"));
    let path = dir.join("wal.log");
    std::fs::write(&path, &wal).unwrap();
    let (code, _stdout, stderr) = run_wal_lint(&path, &db);
    assert_ne!(code, 0);
    assert!(stderr.contains("--replay-only"), "got {stderr:?}");
}
