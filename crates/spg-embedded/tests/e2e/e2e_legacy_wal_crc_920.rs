//! Opening a database checks every WAL record it replays. A record whose
//! checksum fails with intact records after it is corruption, and open
//! refuses rather than replaying altered bytes or silently dropping the
//! rest of the log. Only an incomplete last record is a torn write: the
//! complete prefix is kept, and the torn bytes are cut off so commits made
//! after the reopen are not stranded behind them.

use spg_embedded::{Database, Value, parse_wal_records};
use std::path::{Path, PathBuf};

const V2_SENTINEL: u32 = 0x8000_0000;
const V3_FLAG: u32 = 0x4000_0000;
const V4_AUTO_COMMIT: u8 = 0x10;
const V4_NO_CLOCK: i64 = i64::MIN;

fn scratch(label: &str) -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(&format!("spg-wal-crc-{label}-"))
        .tempdir()
        .unwrap()
}

fn wal_dir(db: &Path) -> PathBuf {
    let mut s = db.as_os_str().to_os_string();
    s.push(".wal");
    PathBuf::from(s)
}

fn chunks(db: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(wal_dir(db))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("wal"))
        .collect();
    v.sort();
    v
}

fn ids(db: &mut Database) -> Vec<i64> {
    db.query("SELECT id FROM t ORDER BY id")
        .unwrap()
        .iter()
        .map(|r| match &r[0] {
            Value::Int(n) => i64::from(*n),
            Value::BigInt(n) => *n,
            other => panic!("id gave {other:?}"),
        })
        .collect()
}

/// One v4 auto-commit record, laid out as releases 7.18 to 7.37 wrote it.
fn v4_record(sql: &str, lsn: u64) -> Vec<u8> {
    let mut body = vec![V4_AUTO_COMMIT];
    body.extend_from_slice(&lsn.to_le_bytes());
    body.extend_from_slice(&V4_NO_CLOCK.to_le_bytes());
    body.extend_from_slice(sql.as_bytes());
    let crc = spg_crypto::crc32::crc32(&body);
    let mut out = ((sql.len() as u32) | V2_SENTINEL | V3_FLAG)
        .to_le_bytes()
        .to_vec();
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&body);
    out
}

/// A database with no snapshot whose only chunk holds `records`.
fn legacy_db(dir: &Path, records: &[Vec<u8>]) -> PathBuf {
    let db = dir.join("db.spg");
    std::fs::create_dir_all(wal_dir(&db)).unwrap();
    let chunk = wal_dir(&db).join(format!("{:016x}_{:016x}.wal", 1u64, 1u64));
    std::fs::write(&chunk, records.concat()).unwrap();
    db
}

const LEGACY_SQL: [&str; 4] = [
    "CREATE TABLE t (id INT NOT NULL PRIMARY KEY)",
    "INSERT INTO t VALUES (1)",
    "INSERT INTO t VALUES (2)",
    "INSERT INTO t VALUES (3)",
];

fn legacy_records() -> Vec<Vec<u8>> {
    LEGACY_SQL
        .iter()
        .enumerate()
        .map(|(i, s)| v4_record(s, i as u64 + 1))
        .collect()
}

#[test]
fn legacy_intact_wal_replays() {
    let dir = scratch("intact");
    let db = legacy_db(dir.path(), &legacy_records());
    let mut h = Database::open_path(&db).unwrap();
    assert_eq!(ids(&mut h), vec![1, 2, 3]);
}

#[test]
fn legacy_v4_payload_byte_flip_is_refused() {
    let dir = scratch("v4-flip");
    let mut recs = legacy_records();
    // "INSERT INTO t VALUES (2)" -> "(7)": still valid SQL, so only the
    // checksum can tell the record was altered.
    let last = recs[2].len() - 2;
    assert_eq!(recs[2][last], b'2');
    recs[2][last] = b'7';
    let db = legacy_db(dir.path(), &recs);
    match Database::open_path(&db) {
        Ok(mut h) => panic!(
            "open accepted a WAL record whose checksum fails; ids {:?}",
            ids(&mut h)
        ),
        Err(e) => {
            let msg = format!("{e:?}");
            assert!(
                msg.contains("CRC"),
                "error does not name the checksum: {msg}"
            );
        }
    }
}

/// Write rows through the current format, crash, and return the only chunk.
fn current_db(dir: &Path) -> (PathBuf, PathBuf) {
    let db = dir.join("db.spg");
    let mut h = Database::open_path(&db).unwrap();
    h.execute("CREATE TABLE t (id INT NOT NULL PRIMARY KEY)")
        .unwrap();
    for i in 1..=4 {
        h.execute(&format!("INSERT INTO t VALUES ({i})")).unwrap();
    }
    h.simulate_crash();
    Database::force_unlock(&db).unwrap();
    let c = chunks(&db);
    assert_eq!(c.len(), 1, "expected one chunk, got {c:?}");
    (db, c[0].clone())
}

#[test]
fn current_mid_file_corruption_is_refused() {
    let dir = scratch("v6-mid");
    let (db, chunk) = current_db(dir.path());
    let mut bytes = std::fs::read(&chunk).unwrap();
    let recs = parse_wal_records(&bytes).unwrap();
    assert!(recs.len() >= 4, "too few records: {}", recs.len());
    let victim = &recs[recs.len() - 2];
    assert_ne!(victim.sql.len(), 0);
    let at = victim.sql.as_ptr() as usize - bytes.as_ptr() as usize;
    drop(recs);
    bytes[at] ^= 0x01;
    std::fs::write(&chunk, &bytes).unwrap();
    match Database::open_path(&db) {
        Ok(mut h) => panic!(
            "open silently truncated a WAL corrupted mid-file; ids {:?}",
            ids(&mut h)
        ),
        Err(e) => {
            let msg = format!("{e:?}");
            assert!(msg.contains("corrupt"), "error does not say corrupt: {msg}");
        }
    }
}

#[test]
fn current_torn_tail_keeps_prefix_and_later_commits() {
    let dir = scratch("v6-torn");
    let (db, chunk) = current_db(dir.path());
    let bytes = std::fs::read(&chunk).unwrap();
    let last = parse_wal_records(&bytes).unwrap().last().unwrap().offset;
    // the last record (row 4) lost its final bytes in the crash
    std::fs::write(&chunk, &bytes[..bytes.len() - 3]).unwrap();
    assert!(bytes.len() - 3 > last);

    let mut h = Database::open_path(&db).unwrap();
    assert_eq!(ids(&mut h), vec![1, 2, 3]);
    h.execute("INSERT INTO t VALUES (5)").unwrap();
    h.simulate_crash();
    Database::force_unlock(&db).unwrap();

    let mut h = Database::open_path(&db).unwrap();
    assert_eq!(ids(&mut h), vec![1, 2, 3, 5]);
}
