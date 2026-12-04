//! A chunk an earlier release wrote carries no synced mark. Zeros in it
//! are where that release's last batch never reached the disk: they are
//! no record, and a record after them was never acknowledged, so open
//! keeps what comes before them and cuts the rest, as it does for an
//! unsynced batch in a chunk this release writes.

use spg_embedded::{Database, Value};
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

#[test]
fn zeros_in_an_unmarked_chunk_are_a_torn_tail() {
    let dir = tempfile::Builder::new()
        .prefix("spg-wal-zero-hole-")
        .tempdir()
        .unwrap();
    let db = dir.path().join("db.spg");
    std::fs::create_dir_all(wal_dir(&db)).unwrap();
    let chunk = wal_dir(&db).join(format!("{:016x}_{:016x}.wal", 1u64, 1u64));
    let mut bytes = [
        v4_record("CREATE TABLE t (id INT NOT NULL PRIMARY KEY)", 1),
        v4_record("INSERT INTO t VALUES (1)", 2),
        v4_record("INSERT INTO t VALUES (2)", 3),
    ]
    .concat();
    // row 3's batch: its first 16 bytes never reached the disk, row 4's
    // record did
    bytes.extend_from_slice(&[0u8; 16]);
    bytes.extend_from_slice(&v4_record("INSERT INTO t VALUES (4)", 5));
    std::fs::write(&chunk, &bytes).unwrap();

    let mut h = Database::open_path(&db).unwrap();
    assert_eq!(ids(&mut h), vec![1, 2]);
    h.execute("INSERT INTO t VALUES (6)").unwrap();
    h.simulate_crash();
    Database::force_unlock(&db).unwrap();
    // the cut tail is not replayed later either
    let mut h = Database::open_path(&db).unwrap();
    assert_eq!(ids(&mut h), vec![1, 2, 6]);
}
