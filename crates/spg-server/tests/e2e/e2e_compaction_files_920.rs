//! 9.2.0 — `COMPACT COLD SEGMENTS` persists every merge it made, whatever
//! another table answers: after a CHECKPOINT and a restart the merged rows
//! are there.

use crate::common;
use crate::e2e_copy_from_wire_round250::pg_connect;
use crate::e2e_scram_client::pg_msg;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use spg_engine::Engine;
use spg_manifest::{CatalogManifest, ColdSegmentEntry, manifest_path};
use spg_storage::{Catalog, IndexKey, RowLocator};
use spg_wire::{Frame, Op, build_query, encode, parse_data_row_batch, parse_error_response};

fn scratch(label: &str) -> PathBuf {
    let nanos = common::unique_nanos();
    let dir = common::tmp_base().join(format!("spg-e2e-compaction-{label}-{nanos}"));
    std::fs::create_dir_all(dir.join("spg.spg/segments")).unwrap();
    dir
}

/// Puts `snapshot` and `segments`, numbered from 0, where a server keeps them.
fn lay_out(dir: &Path, snapshot: &[u8], segments: Vec<Vec<u8>>) {
    let db = dir.join("spg.db");
    std::fs::write(&db, snapshot).unwrap();
    let mut cold_segments = Vec::new();
    for (segment_id, bytes) in (0..).zip(segments) {
        let path = dir.join(format!("spg.spg/segments/seg_{segment_id}.spg"));
        std::fs::write(&path, &bytes).unwrap();
        cold_segments.push(ColdSegmentEntry {
            segment_id,
            path,
            crc32: spg_crypto::crc32::crc32(&bytes),
        });
    }
    let manifest = CatalogManifest {
        catalog_crc32: spg_crypto::crc32::crc32(snapshot),
        cold_segments,
        wal_baseline_offset: 0,
    };
    std::fs::write(manifest_path(&db), manifest.serialize()).unwrap();
}

/// The rows `sql` answers, or its error.
fn run(s: &mut TcpStream, sql: &str) -> Result<usize, String> {
    let mut out = Vec::new();
    encode(&build_query(sql), &mut out).unwrap();
    s.write_all(&out).unwrap();
    let mut rows = 0;
    loop {
        let mut header = [0u8; spg_wire::FRAME_HEADER_LEN];
        s.read_exact(&mut header).unwrap();
        let len = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
        let op = Op::from_byte(header[4]).unwrap();
        let mut payload = vec![0u8; len as usize];
        s.read_exact(&mut payload).unwrap();
        let frame = Frame { op, payload };
        match op {
            Op::DataRow => rows += 1,
            Op::DataRowBatch => rows += parse_data_row_batch(&frame).unwrap().len(),
            Op::CommandComplete => return Ok(rows),
            Op::ErrorResponse | Op::Error => {
                return Err(parse_error_response(&frame).unwrap().to_string());
            }
            _ => {}
        }
    }
}

/// Runs `work` on a server over `dir`'s database, then stops it.
fn on_server<T>(dir: &Path, work: impl FnOnce(&mut TcpStream) -> T) -> T {
    on_both_wires(dir, |s, _| work(s))
}

/// [`on_server`], with the PostgreSQL listener's address too.
fn on_both_wires<T>(dir: &Path, work: impl FnOnce(&mut TcpStream, &str) -> T) -> T {
    let (mut child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .env(
            "SPG_WAL",
            dir.join("wal.log").to_string_lossy().into_owned(),
        )
        .env("SPG_FREEZER_DISABLE", "1")
        .with_pgwire()
        .spawn();
    let mut s = TcpStream::connect(&addrs.native).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let answer = work(&mut s, addrs.pgwire.as_deref().unwrap());
    drop(s);
    // SAFETY: the pid is this live child's
    let _ = unsafe { libc::kill(child.id().cast_signed(), libc::SIGTERM) };
    child.wait().unwrap();
    answer
}

fn assert_found(s: &mut TcpStream, table: &str) {
    for id in 1..=4 {
        let sql = format!("SELECT id FROM {table} WHERE id = {id}");
        assert_eq!(run(s, &sql), Ok(1), "{sql}");
    }
}

/// `good` before `missing` by name, each with two segments; a locator of the
/// second names a row its segment does not hold.
fn one_good_one_failing(label: &str) -> PathBuf {
    let mut engine = Engine::new();
    let mut segments = Vec::new();
    for table in ["good", "missing"] {
        for sql in [
            format!("CREATE TABLE {table} (id int PRIMARY KEY, note text)"),
            format!("INSERT INTO {table} VALUES (1, 'a'), (2, 'b'), (3, 'c'), (4, 'd')"),
        ] {
            engine.execute(&sql).unwrap();
        }
        for _ in 0..2 {
            let index = format!("{table}_pkey");
            let report = engine.freeze_oldest_to_cold(table, &index, 2).unwrap();
            segments.push(report.segment_bytes);
        }
    }
    let mut catalog: Catalog = engine.catalog().clone();
    // a row its segment does not hold
    let astray = RowLocator::Cold {
        segment_id: 2,
        page_offset: 0,
    };
    let t = catalog.get_mut("missing").unwrap();
    t.register_cold_locators("missing_pkey", [(IndexKey::Int(99), astray)])
        .unwrap();
    engine.replace_catalog(catalog);
    let dir = scratch(label);
    lay_out(&dir, &engine.snapshot(), segments);
    dir
}

#[test]
fn merges_survive_the_failure_of_a_later_table() {
    let dir = one_good_one_failing("failure");
    on_server(&dir, |s| {
        let failed = run(s, "COMPACT COLD SEGMENTS").unwrap_err();
        assert!(failed.contains("missing.missing_pkey"), "{failed}");
        assert!(failed.contains("1 other merges were kept"), "{failed}");
        assert_found(s, "good");
        run(s, "CHECKPOINT").unwrap();
    });
    on_server(&dir, |s| {
        assert_found(s, "good");
        assert_found(s, "missing");
    });
}

/// The statement runs in the engine there, which has no disk.
#[test]
fn a_merge_made_over_the_postgresql_wire_survives_a_checkpoint() {
    let dir = one_good_one_failing("pgwire");
    on_both_wires(&dir, |s, pgwire| {
        let mut pg = pg_connect(pgwire);
        for sql in ["COMPACT COLD SEGMENTS", "CHECKPOINT"] {
            let body = [sql.as_bytes(), b"\0"].concat();
            let len = u32::try_from(body.len() + 4).unwrap().to_be_bytes();
            pg.write_all(&[b"Q", &len[..], &body].concat()).unwrap();
            let mut kinds = Vec::new();
            while kinds.last() != Some(&b'Z') {
                kinds.push(pg_msg(&mut pg).0);
            }
            assert!(!kinds.contains(&b'E'), "{sql}");
        }
        assert_found(s, "good");
    });
    assert!(dir.join("spg.spg/segments/seg_4.spg").exists(), "it merged");
    on_server(&dir, |s| assert_found(s, "good"));
}

#[test]
fn a_merged_segment_that_cannot_be_written_holds_the_checkpoint_back() {
    let dir = one_good_one_failing("unwritable");
    // the name the file is written under first
    let blocked = dir.join("spg.spg/segments/seg_4.spg.tmp");
    std::fs::create_dir(&blocked).unwrap();
    on_server(&dir, |s| {
        let failed = run(s, "COMPACT COLD SEGMENTS").unwrap_err();
        assert!(failed.contains("writing a merged segment"), "{failed}");
        let failed = run(s, "CHECKPOINT").unwrap_err();
        assert!(failed.contains("cold segment write failed"), "{failed}");
    });
    on_server(&dir, |s| assert_found(s, "good"));

    on_server(&dir, |s| {
        run(s, "COMPACT COLD SEGMENTS").unwrap_err();
        std::fs::remove_dir(&blocked).unwrap();
        run(s, "CHECKPOINT").unwrap();
    });
    on_server(&dir, |s| assert_found(s, "good"));
}

#[test]
fn a_910_database_compacts_around_its_numeric_segments() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/cold-numeric-910");
    let segment = |id: u32| format!("seg_{id}.spg");
    let read = |p: PathBuf| std::fs::read(p).unwrap();
    let old: Vec<_> = (0..8)
        .map(|id| read(fixture.join("d.spg/segments").join(segment(id))))
        .collect();
    let dir = scratch("fixture");
    lay_out(&dir, &read(fixture.join("d.spgdb")), old.clone());

    on_server(&dir, |s| {
        assert_eq!(run(s, "COMPACT COLD SEGMENTS"), Ok(0));
        assert_eq!(run(s, "SELECT * FROM spg_stat_segment"), Ok(7));
        run(s, "CHECKPOINT").unwrap();
    });
    on_server(&dir, |s| {
        assert_found(s, "a_good");
        assert_eq!(run(s, "SELECT * FROM spg_stat_segment"), Ok(7));
    });
    let manifest = read(manifest_path(&dir.join("spg.db")));
    let listed = CatalogManifest::deserialize(&manifest).unwrap();
    let ids: Vec<u32> = listed.cold_segments.iter().map(|e| e.segment_id).collect();
    assert_eq!(ids, [2, 3, 4, 5, 6, 7, 8]);
    for id in 2..8 {
        let file = dir.join("spg.spg/segments").join(segment(id));
        assert_eq!(read(file), old[id as usize], "segment {id}");
    }
}
