//! Only the batch the WAL had not finished syncing when the machine lost
//! power may be damaged without that being corruption. Such a batch was
//! never acknowledged, and its pages can reach the disk in any order: a
//! hole can sit in front of records that did land. Open keeps what was
//! synced before it and cuts the rest off, as PostgreSQL's recovery ends
//! at the first invalid record. Damage in front of records that were
//! synced still stops the open.

use spg_embedded::{Database, Value, parse_wal_records, sorted_wal_chunks};
use std::fmt::Write;
use std::path::{Path, PathBuf};

fn scratch(label: &str) -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(&format!("spg-wal-unsynced-{label}-"))
        .tempdir()
        .unwrap()
}

fn wal_dir(db: &Path) -> PathBuf {
    let mut s = db.as_os_str().to_os_string();
    s.push(".wal");
    PathBuf::from(s)
}

fn only_chunk(db: &Path) -> PathBuf {
    let v: Vec<PathBuf> = std::fs::read_dir(wal_dir(db))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("wal"))
        .collect();
    assert_eq!(v.len(), 1, "expected one chunk, got {v:?}");
    v[0].clone()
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

/// Insert rows 1 to `n`, one commit each, then crash. Returns the db, its
/// chunk, and the chunk's length after each commit (index i: after row i;
/// index 0: after the CREATE TABLE).
fn rows_then_crash(dir: &Path, n: i64) -> (PathBuf, PathBuf, Vec<u64>) {
    let db = dir.join("db.spg");
    let mut h = Database::open_path(&db).unwrap();
    h.execute("CREATE TABLE t (id INT NOT NULL PRIMARY KEY, b BYTEA)")
        .unwrap();
    let chunk = only_chunk(&db);
    let len = |c: &Path| std::fs::metadata(c).unwrap().len();
    let mut lens = vec![len(&chunk)];
    for i in 1..=n {
        h.execute(&format!("INSERT INTO t VALUES ({i}, NULL)"))
            .unwrap();
        lens.push(len(&chunk));
    }
    h.simulate_crash();
    Database::force_unlock(&db).unwrap();
    (db, chunk, lens)
}

/// Offset of the first record (as `parse_wal_records` lists them) at or
/// after `from`.
fn first_record_at_or_after(bytes: &[u8], from: u64) -> usize {
    parse_wal_records(bytes)
        .unwrap()
        .iter()
        .map(|r| r.offset)
        .find(|&o| o as u64 >= from)
        .unwrap()
}

/// Rows 4 and 5 rewritten as one group-commit batch that a power loss
/// interrupted: row 4's record pages never reached the disk (`fill`),
/// row 5's did. Whatever this build writes at the head of a batch stays.
fn interrupted_batch(fill: u8) -> (tempfile::TempDir, PathBuf) {
    let dir = scratch(&format!("batch-{fill:02x}"));
    let (db, chunk, lens) = rows_then_crash(dir.path(), 5);
    let bytes = std::fs::read(&chunk).unwrap();
    let (l3, l4) = (lens[3], lens[4]);
    let row4 = first_record_at_or_after(&bytes, l3);
    let row5 = first_record_at_or_after(&bytes, l4);
    assert!(row4 < l4 as usize && row5 < bytes.len());
    // a hole a whole number of 4-byte words long: zeroes there read as
    // empty v1 records right up to row 5
    let hole = (l4 as usize - row4) / 4 * 4;
    let mut out = bytes[..row4 + hole].to_vec();
    out[row4..].fill(fill);
    out.extend_from_slice(&bytes[row5..]);
    std::fs::write(&chunk, &out).unwrap();
    (dir, db)
}

fn assert_tail_dropped(db: &Path) {
    let mut h = match Database::open_path(db) {
        Ok(h) => h,
        Err(e) => panic!("open refused a WAL whose damage is all in the unsynced batch: {e:?}"),
    };
    assert_eq!(ids(&mut h), vec![1, 2, 3]);
    h.execute("INSERT INTO t VALUES (6, NULL)").unwrap();
    h.simulate_crash();
    Database::force_unlock(db).unwrap();
    // left in place, the interrupted batch would now sit in front of row 6
    let mut h = Database::open_path(db).unwrap();
    assert_eq!(ids(&mut h), vec![1, 2, 3, 6]);
}

#[test]
fn hole_of_zeros_in_the_unsynced_batch_is_a_torn_tail() {
    let (_dir, db) = interrupted_batch(0x00);
    assert_tail_dropped(&db);
}

#[test]
fn hole_of_stale_bytes_in_the_unsynced_batch_is_a_torn_tail() {
    let (_dir, db) = interrupted_batch(0xAA);
    assert_tail_dropped(&db);
}

fn assert_refused(db: &Path) {
    match Database::open_path(db) {
        Ok(mut h) => panic!(
            "open dropped records that were synced after the damage; ids {:?}",
            ids(&mut h)
        ),
        Err(e) => {
            let msg = format!("{e:?}");
            assert!(msg.contains("corrupt"), "error does not say corrupt: {msg}");
        }
    }
}

#[test]
fn damage_before_synced_records_is_refused() {
    for fill in [None, Some(0x00u8), Some(0xAA)] {
        let dir = scratch("synced");
        let (db, chunk, lens) = rows_then_crash(dir.path(), 4);
        let mut bytes = std::fs::read(&chunk).unwrap();
        // row 2's commit, with rows 3 and 4 synced after it
        let row2 = first_record_at_or_after(&bytes, lens[1]);
        let end = lens[2] as usize;
        match fill {
            None => bytes[end - 1] ^= 0x01,
            Some(f) => bytes[row2..end].fill(f),
        }
        std::fs::write(&chunk, &bytes).unwrap();
        assert_refused(&db);
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

#[test]
fn torn_last_record_carrying_record_images_is_a_torn_tail() {
    let dir = scratch("image");
    let (db, first, lens) = rows_then_crash(dir.path(), 3);
    let bytes = std::fs::read(&first).unwrap();
    // the complete image of row 2's commit, and of everything this build
    // wrote ahead of it in its batch
    let image = &bytes[lens[1] as usize..lens[2] as usize];
    let hex = image.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    });

    let mut h = Database::open_path(&db).unwrap();
    h.execute(&format!(
        "INSERT INTO t VALUES (4, decode('{hex}{hex}', 'hex'))"
    ))
    .unwrap();
    h.simulate_crash();
    Database::force_unlock(&db).unwrap();

    // the reopen started a new chunk
    let chunk = sorted_wal_chunks(&wal_dir(&db)).unwrap().pop().unwrap();
    let bytes = std::fs::read(&chunk).unwrap();
    let at = find(&bytes, image).expect("the image is not in the log");
    // the crash cut the last byte of row 4's record; the first copy of
    // the image stays whole
    let cut = bytes.len() - 1;
    assert!(at + image.len() <= cut);
    std::fs::write(&chunk, &bytes[..cut]).unwrap();

    let mut h = match Database::open_path(&db) {
        Ok(h) => h,
        Err(e) => panic!("open took a record image inside a torn record for a record: {e:?}"),
    };
    assert_eq!(ids(&mut h), vec![1, 2, 3]);
}

#[test]
fn damage_in_the_last_batch_of_a_rotated_chunk_is_refused() {
    let dir = scratch("rotated");
    let db = dir.path().join("db.spg");
    let mut h = Database::open_path(&db).unwrap();
    h.execute("CREATE TABLE t (id INT NOT NULL PRIMARY KEY, b BYTEA)")
        .unwrap();
    h.execute("INSERT INTO t VALUES (1, NULL)").unwrap();
    h.checkpoint().unwrap();
    h.execute("INSERT INTO t VALUES (2, NULL)").unwrap();
    h.simulate_crash();
    Database::force_unlock(&db).unwrap();

    let chunks = sorted_wal_chunks(&wal_dir(&db)).unwrap();
    assert_eq!(chunks.len(), 2, "expected one rotation: {chunks:?}");
    let old = &chunks[0];
    let mut bytes = std::fs::read(old).unwrap();
    // the checkpoint marker is the last batch the old chunk got; rotation
    // synced it before any commit went to the new chunk
    let recs = parse_wal_records(&bytes).unwrap();
    let last = recs.last().unwrap();
    assert_eq!(
        last.type_byte, 0x11,
        "the last record is not the checkpoint marker"
    );
    let at = last.sql.as_ptr() as usize - bytes.as_ptr() as usize;
    drop(recs);
    bytes[at] ^= 0x01;
    std::fs::write(old, &bytes).unwrap();
    assert_refused(&db);
}
