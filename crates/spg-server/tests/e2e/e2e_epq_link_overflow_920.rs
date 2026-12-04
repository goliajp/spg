//! 9.2.0 — a READ COMMITTED statement that waited re-runs whole where an
//! UPDATE's new version is too far on to link.
//!
//! An UPDATE records in the old version's header how many RowIds on its
//! new version sits, in 32 bits. RowIds are per table, never reused and
//! persisted, so in a table that has taken more than 2^32 inserts since an
//! old row was written that distance does not fit. It was written as 0,
//! which a waiter reads as "deleted": session A updates row 0, B runs
//! `UPDATE t SET v = v + 100 WHERE id = 0` and waits, A commits, and B
//! updated nothing. PostgreSQL 18.6 answers `UPDATE 1` and ends 0:101; the
//! waiter now runs the statement again on the whole table there.

use std::path::Path;

use crate::common;
use crate::e2e_epq_reinserted_key_920::interleave;
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

/// Move the RowId cursor of the only table in the snapshot at `db` past
/// 2^32, and seal the snapshot again. Its `rows` rows hold RowIds
/// `1..=rows`: the cursor is the u64 after the last row's header
/// (xmax 0, flags, RowId).
fn push_rowids_past_u32(db: &Path, rows: u64) {
    let mut buf = std::fs::read(db).expect("snapshot");
    let mut pattern = 0u64.to_le_bytes().to_vec();
    pattern.push(0); // flags, matched as anything
    pattern.extend_from_slice(&rows.to_le_bytes());
    pattern.extend_from_slice(&(rows + 1).to_le_bytes());
    let fits = |w: &[u8]| w[..8] == pattern[..8] && w[9..] == pattern[9..];
    let at: Vec<usize> = (0..buf.len() - pattern.len())
        .filter(|&i| fits(&buf[i..i + pattern.len()]))
        .collect();
    assert_eq!(at.len(), 1, "the cursor after RowId {rows}: {at:?}");
    let cursor = at[0] + 17;
    buf[cursor..cursor + 8].copy_from_slice(&(rows + 1 + (1 << 32)).to_le_bytes());
    let body = buf.len() - 4;
    let crc = spg_crypto::crc32c::crc32c(&buf[..body]);
    buf[body..].copy_from_slice(&crc.to_le_bytes());
    std::fs::write(db, buf).unwrap();
}

#[test]
fn a_waiter_reruns_where_a_new_version_is_too_far_on_to_link() {
    let dir = unique_dir();
    let spawn = || {
        let (raw, addrs) = common::ServerBuilder::new()
            .arg_path(&dir.join("d.spgdb"))
            .arg("-")
            .arg_path(&dir.join("d.wal"))
            .with_pgwire()
            .spawn();
        (common::ChildGuard(raw), addrs.pgwire.expect("pgwire"))
    };
    let (mut guard, addr) = spawn();
    let mut s = connect(&addr);
    ok(&mut s, "CREATE TABLE t (id int PRIMARY KEY, v int)");
    ok(
        &mut s,
        "INSERT INTO t SELECT g, g FROM generate_series(0, 56) g",
    );
    ok(&mut s, "CHECKPOINT");
    drop(s);
    let _ = guard.0.kill(); // SIGKILL
    let _ = guard.0.wait();
    push_rowids_past_u32(&dir.join("d.spgdb"), 57);
    let (_guard, addr) = spawn();
    let (r, rows) = interleave(
        &addr,
        &[],
        &["UPDATE t SET v = 1 WHERE id = 0"],
        "UPDATE t SET v = v + 100 WHERE id = 0",
        false,
        "SELECT id, v FROM t WHERE id < 2 ORDER BY id",
    );
    assert_eq!(r, Ok((String::from("UPDATE 1"), Vec::new())));
    assert_eq!(rows, ["0|101", "1|1"]);
}
