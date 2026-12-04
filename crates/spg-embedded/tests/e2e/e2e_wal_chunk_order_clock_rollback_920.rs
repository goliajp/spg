//! A WAL chunk is named `<unix_us>_<leading_lsn>.wal`. When the system
//! clock steps back between two rotations, the later chunk carries the
//! smaller timestamp; replay must still apply it after the earlier one.

use spg_embedded::{Database, QueryResult, parse_wal_records};
use std::path::{Path, PathBuf};

struct Scratch(PathBuf);
impl Scratch {
    fn new(label: &str) -> Self {
        let p = std::env::temp_dir().join("spg-tests").join(format!(
            "spg-embedded-chunk-order-{label}-{}-{}",
            crate::common::unique_nanos(),
            std::process::id()
        ));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn wal_dir_of(db_path: &Path) -> PathBuf {
    let mut name = db_path.file_name().unwrap().to_os_string();
    name.push(".wal");
    db_path.with_file_name(name)
}

/// The bytes of a one-chunk log holding `CREATE TABLE t` then
/// `INSERT INTO t`, split at the INSERT: (head, head LSN, tail, tail LSN).
fn split_log(dir: &Path) -> (Vec<u8>, u64, Vec<u8>, u64) {
    let db_path = dir.join("src.db");
    {
        let mut db = Database::open_path(&db_path).unwrap();
        db.set_checkpoint_threshold_bytes(u64::MAX);
        db.execute("CREATE TABLE t (id INT NOT NULL)").unwrap();
        db.execute("INSERT INTO t VALUES (7)").unwrap();
        db.simulate_crash();
    }
    let chunks: Vec<PathBuf> = std::fs::read_dir(wal_dir_of(&db_path))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("wal"))
        .collect();
    assert_eq!(chunks.len(), 1, "{chunks:?}");
    let bytes = std::fs::read(&chunks[0]).unwrap();
    let records = parse_wal_records(&bytes).unwrap();
    let mut lsns: Vec<(u64, usize)> = records
        .iter()
        .filter_map(|r| r.commit_lsn.map(|l| (l, r.offset)))
        .collect();
    lsns.sort();
    assert!(lsns.len() >= 2, "{lsns:?}");
    let (create_lsn, _) = lsns[0];
    let (insert_lsn, insert_off) = *lsns.last().unwrap();
    assert!(create_lsn < insert_lsn && insert_off > 0, "{lsns:?}");
    (
        bytes[..insert_off].to_vec(),
        create_lsn,
        bytes[insert_off..].to_vec(),
        insert_lsn,
    )
}

/// Lay the two halves down as chunks stamped `head_us` / `tail_us`,
/// open the database (or point-in-time restore it from an empty
/// snapshot) and return what `SELECT id FROM t` answers.
fn open_with_stamps(label: &str, head_us: u64, tail_us: u64, restore: bool) -> Vec<String> {
    let scratch = Scratch::new(label);
    let (head, head_lsn, tail, tail_lsn) = split_log(&scratch.0);
    let db_path = scratch.0.join("d.db");
    let wal = wal_dir_of(&db_path);
    std::fs::create_dir_all(&wal).unwrap();
    std::fs::write(
        wal.join(format!("{head_us:016x}_{head_lsn:016x}.wal")),
        head,
    )
    .unwrap();
    std::fs::write(
        wal.join(format!("{tail_us:016x}_{tail_lsn:016x}.wal")),
        tail,
    )
    .unwrap();
    let mut db = if restore {
        let empty = Database::open_in_memory().snapshot();
        Database::restore_from_wal(&empty, &wal, &|_, _| true)
            .unwrap()
            .0
    } else {
        Database::open_path(&db_path).unwrap()
    };
    match db.execute("SELECT id FROM t").unwrap() {
        QueryResult::Rows { rows, .. } => rows.iter().map(|r| format!("{r:?}")).collect(),
        other => panic!("{other:?}"),
    }
}

const T0: u64 = 0x0006_6000_0000_0000;

#[test]
fn e2e_wal_chunk_order_clock_rollback_920_control() {
    // clock moving forward: the split log itself replays whole
    let rows = open_with_stamps("fwd", T0, T0 + 1_000_000, false);
    assert_eq!(rows.len(), 1, "{rows:?}");
}

#[test]
fn e2e_wal_chunk_order_clock_rollback_920() {
    // the second chunk was created after the clock stepped back an hour
    let rows = open_with_stamps("back", T0, T0 - 3_600_000_000, false);
    assert_eq!(rows.len(), 1, "{rows:?}");
}

#[test]
fn e2e_wal_chunk_order_clock_rollback_920_pitr_restore() {
    // spgctl pitr-restore replays a chunk directory the same way
    let rows = open_with_stamps("pitr", T0, T0 - 3_600_000_000, true);
    assert_eq!(rows.len(), 1, "{rows:?}");
}
