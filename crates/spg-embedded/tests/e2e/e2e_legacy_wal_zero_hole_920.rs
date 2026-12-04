//! A chunk an earlier release wrote carries no synced mark. Zeros in it
//! are where that release's last batch never reached the disk. With
//! nothing intact after them they are a torn tail: open keeps what comes
//! before them and cuts the rest, as it does for an unsynced batch in a
//! chunk this release writes. An intact record after them may be one that
//! release acknowledged after reading the zeros as empty records, so open
//! refuses and names `spg wal-salvage`, which keeps the cut bytes.

use spg_embedded::{Database, Value, salvage_wal};
use std::path::{Path, PathBuf};

const V2_SENTINEL: u32 = 0x8000_0000;
const V3_FLAG: u32 = 0x4000_0000;
const V4_AUTO_COMMIT: u8 = 0x10;
const V4_NO_CLOCK: i64 = i64::MIN;

fn wal_dir(db: &Path) -> PathBuf {
    let mut s = db.as_os_str().to_os_string();
    s.push(".wal");
    PathBuf::from(s)
}

fn chunk_path(db: &Path, seq: u64) -> PathBuf {
    wal_dir(db).join(format!("{:016x}_{seq:016x}.wal", 1u64))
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

/// A database whose first chunk holds rows 1 and 2, then `tail`; its
/// path and the offset `tail` starts at.
fn with_tail(tail: &[u8]) -> (tempfile::TempDir, PathBuf, usize) {
    let dir = tempfile::Builder::new()
        .prefix("spg-wal-zero-hole-")
        .tempdir()
        .unwrap();
    let db = dir.path().join("db.spg");
    std::fs::create_dir_all(wal_dir(&db)).unwrap();
    let mut bytes = [
        v4_record("CREATE TABLE t (id INT NOT NULL PRIMARY KEY)", 1),
        v4_record("INSERT INTO t VALUES (1)", 2),
        v4_record("INSERT INTO t VALUES (2)", 3),
    ]
    .concat();
    let at = bytes.len();
    bytes.extend_from_slice(tail);
    std::fs::write(chunk_path(&db, 1), &bytes).unwrap();
    (dir, db, at)
}

fn assert_refused(db: &Path) {
    match Database::open_path(db) {
        Ok(_) => panic!("open dropped an intact record after zeros"),
        Err(e) => {
            let msg = format!("{e}");
            assert!(msg.contains("WAL corrupt"), "{msg}");
            assert!(
                msg.contains(&format!("spg wal-salvage --db {}", db.display())),
                "{msg}"
            );
        }
    }
    Database::force_unlock(db).unwrap();
}

#[test]
fn zeros_with_nothing_intact_after_are_a_torn_tail() {
    // row 3's batch: its first 16 bytes never reached the disk, and only
    // part of the rest did
    let mut tail = vec![0u8; 16];
    tail.extend_from_slice(&v4_record("INSERT INTO t VALUES (3)", 4)[16..30]);
    let (_dir, db, _) = with_tail(&tail);

    let mut h = Database::open_path(&db).unwrap();
    assert_eq!(ids(&mut h), vec![1, 2]);
    h.execute("INSERT INTO t VALUES (6)").unwrap();
    h.simulate_crash();
    Database::force_unlock(&db).unwrap();
    // the cut tail is not replayed later either
    let mut h = Database::open_path(&db).unwrap();
    assert_eq!(ids(&mut h), vec![1, 2, 6]);
}

#[test]
fn zeros_before_an_intact_record_refuse_open_and_salvage_keeps_them() {
    let mut tail = vec![0u8; 16];
    tail.extend_from_slice(&v4_record("INSERT INTO t VALUES (4)", 5));
    let (_dir, db, at) = with_tail(&tail);
    let chunk = chunk_path(&db, 1);
    let before = std::fs::read(&chunk).unwrap();

    assert_refused(&db);
    // open deleted nothing
    assert_eq!(std::fs::read(&chunk).unwrap(), before);

    let s = salvage_wal(&db).unwrap().expect("damage to salvage");
    assert_eq!(s.cut_at, at as u64);
    assert_eq!(std::fs::read(&chunk).unwrap(), &before[..at]);
    assert_eq!(std::fs::read(&s.saved_to).unwrap(), &before[at..]);
    let mut h = Database::open_path(&db).unwrap();
    assert_eq!(ids(&mut h), vec![1, 2]);
}

#[test]
fn zeros_before_an_intact_record_in_an_earlier_chunk_refuse_open() {
    // replaying the next chunk past the zeros would skip row 4 and apply
    // row 6 after row 2
    let mut tail = vec![0u8; 16];
    tail.extend_from_slice(&v4_record("INSERT INTO t VALUES (4)", 5));
    let (_dir, db, at) = with_tail(&tail);
    let first = chunk_path(&db, 1);
    let second = chunk_path(&db, 6);
    std::fs::write(&second, v4_record("INSERT INTO t VALUES (6)", 6)).unwrap();
    let before = std::fs::read(&first).unwrap();
    let later = std::fs::read(&second).unwrap();

    assert_refused(&db);
    assert_eq!(std::fs::read(&first).unwrap(), before);
    assert_eq!(std::fs::read(&second).unwrap(), later);

    let s = salvage_wal(&db).unwrap().expect("damage to salvage");
    assert_eq!(std::fs::read(&s.saved_to).unwrap(), &before[at..]);
    assert_eq!(s.moved.len(), 1);
    assert_eq!(std::fs::read(&s.moved[0].1).unwrap(), later);
    assert!(!second.exists());
    let mut h = Database::open_path(&db).unwrap();
    assert_eq!(ids(&mut h), vec![1, 2]);
}
