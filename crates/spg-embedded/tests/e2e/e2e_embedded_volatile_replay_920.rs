//! A write the log can only hold as its statement (here: a table numbered
//! by a sequence) is replayed by running the statement again. Its clock
//! and random readings must be the ones it first drew on, or every
//! `now()`, `random()` and `clock_timestamp()` default comes back with
//! the moment and state of the replay.

use spg_embedded::{Database, parse_wal_records, revert_wal_to_seq, sorted_wal_chunks};
use std::path::{Path, PathBuf};
use std::time::Duration;

struct Scratch(PathBuf);
impl Scratch {
    fn new(label: &str) -> Self {
        let p = std::env::temp_dir().join("spg-tests").join(format!(
            "spg-embedded-volatile-{label}-{}-{}",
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

const SELECT: &str = "SELECT id, created_at::text, r::text, w::text, note FROM t ORDER BY id";

fn rows(db: &mut Database) -> String {
    format!("{:?}", db.query(SELECT).unwrap())
}

/// A crashed database whose log holds the writes as statements; the
/// rows as they were before the crash.
fn crashed(db_path: &Path) -> String {
    let mut db = Database::open_path(db_path).unwrap();
    db.set_checkpoint_threshold_bytes(u64::MAX);
    db.execute(
        "CREATE TABLE t (id serial PRIMARY KEY, created_at timestamptz DEFAULT now(), \
         r float8 DEFAULT random(), w timestamptz DEFAULT clock_timestamp(), note text)",
    )
    .unwrap();
    db.execute("INSERT INTO t (note) VALUES ('a'), ('b')")
        .unwrap();
    db.execute("INSERT INTO t DEFAULT VALUES").unwrap();
    db.execute(
        "INSERT INTO t (note) SELECT (random() * 1e9)::bigint::text || ' ' || clock_timestamp()::text",
    )
    .unwrap();
    let before = rows(&mut db);
    db.simulate_crash();
    Database::force_unlock(db_path).unwrap();
    before
}

/// The writes reached the log as statement text, the case this covers.
fn assert_logged_as_text(db_path: &Path) {
    let mut text = 0;
    for chunk in sorted_wal_chunks(&wal_dir_of(db_path)).unwrap() {
        let bytes = std::fs::read(chunk).unwrap();
        text += parse_wal_records(&bytes)
            .unwrap()
            .iter()
            .filter(|r| r.type_byte == 0x10 && r.sql.starts_with(b"INSERT"))
            .count();
    }
    assert_eq!(text, 3, "the inserts were not logged as statements");
}

#[test]
fn recovery_replays_a_statement_on_the_clock_and_random_state_it_drew() {
    let s = Scratch::new("open");
    let db_path = s.0.join("app.db");
    let before = crashed(&db_path);
    assert_logged_as_text(&db_path);
    // a replay that read the clock again would see a later instant
    std::thread::sleep(Duration::from_millis(50));
    let mut db = Database::open_path(&db_path).unwrap();
    assert_eq!(rows(&mut db), before);
}

#[test]
fn revert_replays_a_statement_on_the_clock_and_random_state_it_drew() {
    let s = Scratch::new("revert");
    let db_path = s.0.join("app.db");
    let before = crashed(&db_path);
    std::thread::sleep(Duration::from_millis(50));
    let out = s.0.join("reverted.db");
    revert_wal_to_seq(wal_dir_of(&db_path), u64::MAX, &out).unwrap();
    let mut db = Database::restore(&std::fs::read(&out).unwrap()).unwrap();
    assert_eq!(rows(&mut db), before);
}

#[test]
fn qualified_statistics_columns_survive_statement_replay() {
    let scratch = Scratch::new("statistics");
    let path = scratch.0.join("app.db");
    let mut db = Database::open_path(&path).unwrap();
    db.set_checkpoint_threshold_bytes(u64::MAX);
    for sql in [
        "CREATE SCHEMA s",
        "CREATE TABLE s.t (a int, b int)",
        "CREATE STATISTICS ON (spg.s.t.a), (t.b) FROM s.t AS ignored",
        "BEGIN",
        "CREATE STATISTICS rolled_back ON (s.t.a), b FROM s.t",
        "ROLLBACK",
    ] {
        db.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    let catalog = "SELECT stxname, stxkeys::text, stxexprs IS NULL FROM pg_statistic_ext";
    let before = db.query(catalog).unwrap();
    assert_eq!(before.len(), 1);
    db.simulate_crash();
    Database::force_unlock(&path).unwrap();
    assert!(
        sorted_wal_chunks(&wal_dir_of(&path))
            .unwrap()
            .iter()
            .any(|chunk| {
                let bytes = std::fs::read(chunk).unwrap();
                parse_wal_records(&bytes).unwrap().iter().any(|r| {
                    r.type_byte == 0x10 && r.sql.starts_with(b"CREATE STATISTICS ON (spg.s.t.a)")
                })
            })
    );
    let mut recovered = Database::open_path(&path).unwrap();
    assert_eq!(
        format!("{:?}", recovered.query(catalog).unwrap()),
        format!("{before:?}")
    );
}

#[test]
fn statistics_cast_keys_survive_statement_replay() {
    let scratch = Scratch::new("statistics-casts");
    let path = scratch.0.join("app.db");
    let mut db = Database::open_path(&path).unwrap();
    db.set_checkpoint_threshold_bytes(u64::MAX);
    for sql in [
        "CREATE SCHEMA s",
        "CREATE TABLE s.t (a int, b bigint)",
        "CREATE STATISTICS ON (spg.s.t.a::pg_catalog.int4), (CAST(b AS bigint)) FROM s.t",
        "BEGIN",
        "CREATE STATISTICS rolled_back ON (a::int), b FROM s.t",
        "ROLLBACK",
    ] {
        db.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    let catalog = "SELECT stxname, stxkeys::text, stxexprs IS NULL FROM pg_statistic_ext";
    let before = db.query(catalog).unwrap();
    assert_eq!(before.len(), 1);
    assert!(
        sorted_wal_chunks(&wal_dir_of(&path))
            .unwrap()
            .iter()
            .any(|chunk| {
                let bytes = std::fs::read(chunk).unwrap();
                parse_wal_records(&bytes).unwrap().iter().any(|r| {
                    r.type_byte == 0x10
                        && r.sql
                            .windows(b"pg_catalog.int4".len())
                            .any(|w| w == b"pg_catalog.int4")
                })
            })
    );
    db.simulate_crash();
    Database::force_unlock(&path).unwrap();
    let mut recovered = Database::open_path(&path).unwrap();
    assert_eq!(recovered.query(catalog).unwrap(), before);
}

#[test]
fn modified_statistics_cast_keys_survive_statement_replay() {
    let scratch = Scratch::new("statistics-modified-casts");
    let path = scratch.0.join("app.db");
    let mut db = Database::open_path(&path).unwrap();
    db.set_checkpoint_threshold_bytes(u64::MAX);
    for sql in [
        "CREATE TABLE measurements (id int, label varchar(1000), amount numeric(8,2), measured timestamp(3), raw timestamp, zoned timestamptz, rounded numeric(8,-2), limited timestamp(6))",
        "CREATE STATISTICS measured_keys ON id, (CAST(label AS character varying(1000))), (amount::numeric(8,2)), (measured::timestamp(3) without time zone), (raw::timestamp without time zone), (zoned::pg_catalog.timestamptz), (rounded::numeric(8,-2)), (limited::timestamp(7)) FROM measurements",
    ] {
        db.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    let catalog = "SELECT stxkeys::text, stxexprs IS NULL, pg_get_statisticsobjdef(oid) FROM pg_statistic_ext WHERE stxname='measured_keys'";
    let before = db.query(catalog).unwrap();
    assert_eq!(before.len(), 1);
    let written_casts: [&[u8]; 7] = [
        b"character varying(1000)",
        b"::numeric(8,2)",
        b"::timestamp(3) without time zone",
        b"::timestamp without time zone",
        b"::pg_catalog.timestamptz",
        b"::numeric(8,-2)",
        b"::timestamp(7)",
    ];
    assert!(
        sorted_wal_chunks(&wal_dir_of(&path))
            .unwrap()
            .iter()
            .any(|chunk| {
                let bytes = std::fs::read(chunk).unwrap();
                parse_wal_records(&bytes).unwrap().iter().any(|r| {
                    r.type_byte == 0x10
                        && written_casts
                            .iter()
                            .all(|cast| r.sql.windows(cast.len()).any(|part| part == *cast))
                })
            })
    );
    db.simulate_crash();
    Database::force_unlock(&path).unwrap();
    let mut recovered = Database::open_path(&path).unwrap();
    assert_eq!(recovered.query(catalog).unwrap(), before);
}

#[test]
fn sampled_views_keep_their_definition_and_seed_after_reopening() {
    let scratch = Scratch::new("sampled-view");
    let path = scratch.0.join("app.db");
    let mut db = Database::open_path(&path).unwrap();
    for sql in [
        "CREATE TABLE t (id int)",
        "INSERT INTO t SELECT generate_series(1, 64)",
        "CREATE VIEW picked AS SELECT id AS chosen FROM t \
         TABLESAMPLE BERNOULLI (40) REPEATABLE (1) WHERE id > 2",
    ] {
        db.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    let definition = "SELECT definition FROM pg_views WHERE viewname = 'picked'";
    let selected = "SELECT chosen FROM picked ORDER BY chosen";
    let before = db.query(selected).unwrap();
    assert!(
        (1..62).contains(&before.len()),
        "sample size: {}",
        before.len()
    );
    assert_eq!(db.query(selected).unwrap(), before);
    let text = format!("{:?}", db.query(definition).unwrap());
    assert!(
        text.contains("TABLESAMPLE bernoulli (40) REPEATABLE (1)"),
        "{text}"
    );
    assert!(!text.contains("__tsm_fract"), "{text}");
    drop(db);

    let mut reopened = Database::open_path(&path).unwrap();
    assert_eq!(reopened.query(selected).unwrap(), before);
    assert_eq!(format!("{:?}", reopened.query(definition).unwrap()), text);
}

/// Many rows at once, and one prepared statement run several times: each
/// row's drawn key is its own again, so none is refused as a duplicate.
#[test]
fn many_rows_with_a_drawn_key_come_back_as_they_were() {
    let s = Scratch::new("bulk");
    let db_path = s.0.join("app.db");
    let bulk = "SELECT g::text, id, r::text, w::text FROM b ORDER BY n";
    let mut db = Database::open_path(&db_path).unwrap();
    db.set_checkpoint_threshold_bytes(u64::MAX);
    for sql in [
        "CREATE TABLE b (g uuid PRIMARY KEY DEFAULT gen_random_uuid(), id int, \
         r float8 DEFAULT random(), w timestamptz DEFAULT clock_timestamp(), n serial)",
        "INSERT INTO b (id) VALUES (1), (2), (3)",
        "INSERT INTO b (id) SELECT x FROM generate_series(4, 6) x",
    ] {
        db.execute(sql).unwrap();
    }
    let one = db.prepare("INSERT INTO b (id) VALUES ($1)").unwrap();
    for id in 7..10 {
        db.execute_prepared(&one, &[spg_embedded::Value::Int(id)])
            .unwrap();
    }
    let before = db.query(bulk).unwrap();
    assert_eq!(before.len(), 9);
    for _ in 0..2 {
        db.simulate_crash();
        Database::force_unlock(&db_path).unwrap();
        db = Database::open_path(&db_path).unwrap();
        assert_eq!(db.query(bulk).unwrap(), before);
    }
}
