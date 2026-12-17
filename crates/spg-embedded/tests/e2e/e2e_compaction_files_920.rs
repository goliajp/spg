//! 9.2.0 — segments a compaction merged outlive the process, whatever
//! another table of the same pass answers; and segments it has to leave as
//! they are do not make the background pass rewrite the others every tick.
//!
//! `xtests/upgrade-fixtures/cold-numeric-910` is a database spg-embedded
//! 9.1.0 left: tables `a_good`, `b_price`, `c_tail` and `d_wide`, each with
//! two cold segments, all but the first with a NUMERIC column.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use spg_embedded::{Database, FreezerOptions, QueryResult};
use spg_storage::{IndexKey, RowLocator};

fn scratch(label: &str) -> PathBuf {
    let nanos = crate::common::unique_nanos();
    let dir = std::env::temp_dir()
        .join("spg-tests")
        .join(format!("spg-embed-compaction-{label}-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// A copy of the 9.1.0 database, opened.
fn opened_910(dir: &Path) -> Database {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/cold-numeric-910");
    copy_tree(&fixture, dir);
    let db = Database::open_path(dir.join("d.spgdb")).unwrap();
    assert_eq!(db.cold_segment_count(), 8);
    db
}

/// `good` before `missing` by name, each with two segments; a locator of the
/// second names a row its segment does not hold.
fn one_good_one_failing(dir: &Path) -> Database {
    let mut db = Database::open_path(dir.join("d.spgdb")).unwrap();
    for table in ["good", "missing"] {
        for sql in [
            format!("CREATE TABLE {table} (id int PRIMARY KEY, note text)"),
            format!("INSERT INTO {table} VALUES (1, 'n1'), (2, 'n2'), (3, 'n3'), (4, 'n4')"),
        ] {
            db.execute(&sql).unwrap();
        }
        for _ in 0..2 {
            db.freeze_oldest_to_cold(table, &format!("{table}_pkey"), 2)
                .unwrap();
        }
    }
    let mut catalog = db.engine().catalog().clone();
    let astray = RowLocator::Cold {
        segment_id: 2,
        page_offset: 0,
    };
    catalog
        .get_mut("missing")
        .unwrap()
        .register_cold_locators("missing_pkey", [(IndexKey::Int(99), astray)])
        .unwrap();
    db.engine_mut().replace_catalog(catalog);
    db
}

fn note_of(db: &mut Database, table: &str, id: i32) -> String {
    let sql = format!("SELECT note FROM {table} WHERE id = {id}");
    let rows = db.query(&sql).unwrap();
    assert_eq!(rows.len(), 1, "{sql}");
    format!("{:?}", rows[0])
}

fn checkpoint_and_reopen(mut db: Database, dir: &Path) -> Database {
    db.checkpoint().unwrap();
    drop(db);
    Database::open_path(dir.join("d.spgdb")).unwrap()
}

fn crash_and_reopen(db: Database, dir: &Path) -> Database {
    db.simulate_crash();
    Database::force_unlock(dir.join("d.spgdb")).unwrap();
    Database::open_path(dir.join("d.spgdb")).unwrap()
}

fn freezer(threshold: usize) -> FreezerOptions {
    FreezerOptions {
        tick: Duration::from_millis(5),
        hot_tier_bytes: 0,
        batch_rows: 1,
        compact_when_segments_exceed: threshold,
        compact_target_bytes: 1 << 30,
    }
}

fn segment_file(dir: &Path, id: u32) -> PathBuf {
    dir.join(format!("d.spg/segments/seg_{id}.spg"))
}

fn assert_found(db: &mut Database, table: &str) {
    for id in 1..=4 {
        let note = note_of(db, table, id);
        assert!(note.contains(&format!("n{id}")), "{table} {id}: {note}");
    }
}

/// Runs the background freezer until `done`.
fn run_freezer(db: Database, opts: FreezerOptions, done: impl Fn(&Database) -> bool) -> Database {
    let db = Arc::new(Mutex::new(db));
    let mut handle = Database::spawn_background_freezer(db.clone(), opts);
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done(&db.lock().unwrap()) {
        assert!(Instant::now() < deadline, "the freezer never got there");
        std::thread::sleep(Duration::from_millis(10));
    }
    handle.stop();
    drop(handle);
    Arc::into_inner(db).unwrap().into_inner().unwrap()
}

#[test]
fn a_background_merge_survives_the_failure_of_a_later_table() {
    let dir = scratch("background");
    let mut db = one_good_one_failing(&dir);
    db.execute("CREATE TABLE warm (id int PRIMARY KEY)")
        .unwrap();
    db.execute("INSERT INTO warm VALUES (1)").unwrap();
    let merged = |db: &Database| db.engine().catalog().cold_segment(0).is_none();
    let db = run_freezer(db, freezer(1), merged);
    // the pass itself writes the files, before any checkpoint
    for id in db.engine().catalog().cold_segment_ids_global() {
        assert!(segment_file(&dir, id).exists(), "segment {id}");
    }
    let mut db = checkpoint_and_reopen(db, &dir);
    assert_found(&mut db, "good");
    assert_found(&mut db, "missing");
}

/// The disk after a crash holds either the sources and a snapshot naming
/// them, or the merged segment and one naming that, whatever the manifest.
#[test]
fn a_crash_at_any_step_of_a_merge_loses_nothing() {
    let dir = scratch("crash");
    let mut db = one_good_one_failing(&dir);
    db.execute("CREATE TABLE warm (id int PRIMARY KEY)")
        .unwrap();
    db.execute("INSERT INTO warm VALUES (1)").unwrap();
    db.checkpoint().unwrap();
    let merged = |db: &Database| db.engine().catalog().cold_segment(0).is_none();
    let db = run_freezer(db, freezer(1), merged);
    let mut db = crash_and_reopen(db, &dir);
    assert_found(&mut db, "good");

    let manifest = spg_manifest::manifest_path(&dir.join("d.spgdb"));
    let earlier = std::fs::read(&manifest).unwrap();
    let QueryResult::Rows { rows, .. } = db.execute("COMPACT COLD SEGMENTS").unwrap() else {
        panic!("a row per merge");
    };
    assert_eq!(rows.len(), 1, "{rows:?}");
    db.checkpoint().unwrap();
    assert_ne!(std::fs::read(&manifest).unwrap(), earlier);
    std::fs::write(&manifest, earlier).unwrap();
    let mut db = crash_and_reopen(db, &dir);
    assert_found(&mut db, "good");
}

#[test]
fn a_merged_segment_that_cannot_be_written_holds_the_checkpoint_back() {
    let dir = scratch("unwritable");
    let mut db = one_good_one_failing(&dir);
    db.checkpoint().unwrap();
    // the name the file is written under first
    let blocked = segment_file(&dir, 4).with_extension("spg.tmp");
    std::fs::create_dir(&blocked).unwrap();
    db.execute("COMPACT COLD SEGMENTS").unwrap();
    db.checkpoint().unwrap_err();
    std::fs::remove_dir(&blocked).unwrap();
    let mut db = checkpoint_and_reopen(db, &dir);
    assert_found(&mut db, "good");
}

#[test]
fn the_statement_keeps_its_merges_and_names_the_table_that_failed() {
    let dir = scratch("statement");
    let mut db = one_good_one_failing(&dir);
    let QueryResult::Rows { rows, .. } = db.execute("COMPACT COLD SEGMENTS").unwrap() else {
        panic!("a row per merge");
    };
    assert_eq!(rows.len(), 1, "{rows:?}");
    let notices = format!("{:?}", db.engine_mut().take_notices());
    assert!(
        notices.contains("missing.missing_pkey was not compacted"),
        "{notices}"
    );
    let mut db = checkpoint_and_reopen(db, &dir);
    assert_found(&mut db, "good");
}

#[test]
fn a_910_database_compacts_around_its_numeric_segments() {
    let dir = scratch("fixture");
    let mut db = opened_910(&dir);
    let file = |id: u32| std::fs::read(segment_file(&dir, id)).unwrap();
    let before: Vec<_> = (2..8).map(file).collect();
    let QueryResult::Rows { rows, .. } = db.execute("COMPACT COLD SEGMENTS").unwrap() else {
        panic!("a row per merge");
    };
    assert_eq!(rows.len(), 1, "a_good alone: {rows:?}");
    let mut db = checkpoint_and_reopen(db, &dir);
    for (id, text) in [(1, "one"), (2, "two"), (3, "three"), (4, "four")] {
        let note = note_of(&mut db, "a_good", id);
        assert!(note.contains(text), "{id}: {note}");
    }
    let catalog = db.engine().catalog();
    for (id, bytes) in (2..8).zip(&before) {
        assert_eq!(file(id), *bytes, "segment {id}");
        assert_eq!(catalog.cold_segment(id).unwrap().bytes(), bytes);
    }
}

#[test]
fn segments_left_out_do_not_make_every_tick_merge_the_others() {
    const ROWS: usize = 40;
    let dir = scratch("ticks");
    let mut db = opened_910(&dir);
    db.execute("CREATE TABLE warm (id int PRIMARY KEY)")
        .unwrap();
    for id in 0..ROWS {
        db.execute(&format!("INSERT INTO warm VALUES ({id})"))
            .unwrap();
    }
    let frozen = |db: &Database| db.engine().catalog().get("warm").unwrap().row_count() == 0;
    // fewer than the six segments that cannot merge
    let mut db = run_freezer(db, freezer(4), frozen);
    let catalog = db.engine().catalog();
    for id in 2..8 {
        assert!(catalog.cold_segment(id).is_some(), "segment {id}");
    }
    let merges = catalog.cold_segment_slot_count() - 8 - ROWS;
    assert!(merges > 0, "the pass ran");
    assert!(merges <= ROWS / 4, "{merges} merges of {ROWS} new segments");
    for id in 0..ROWS {
        let rows = db.query(&format!("SELECT id FROM warm WHERE id = {id}"));
        assert_eq!(rows.unwrap().len(), 1, "{id}");
    }
}
