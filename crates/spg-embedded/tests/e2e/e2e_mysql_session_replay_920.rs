//! 9.2.0 — a statement the embedded log holds as text is replayed in the
//! session it ran in.
//!
//! Recovery ran every text on the session it had, the fresh PostgreSQL
//! one, whatever session wrote it. Measured on 282b0565d, after
//! `SET sql_mode = ''` (MySQL: backslash escapes, not strict) and a crash:
//! `UPDATE k SET s = 'toolong'` on a `varchar(3)` came back as the old
//! value with the statement quarantined, `UPDATE k SET s = 'x\';y'` was
//! cut at its `;` and stored `x\`, `DELETE FROM k WHERE s = "o"` deleted
//! nothing, and a PostgreSQL session's `SET search_path = s1` before a
//! `CREATE TABLE` put the table in `public`.
//!
//! Every case writes, reads, checks that the log holds the records it is
//! about (so a case that came to be logged as rows fails instead of
//! passing), crashes, opens, and reads the same with nothing quarantined.

use spg_embedded::{Database, Value, parse_wal_records, revert_wal_to_seq, sorted_wal_chunks};
use std::path::{Path, PathBuf};

pub(crate) const SESSION: u8 = 0x06;
pub(crate) const TEXT: u8 = 0x10;
pub(crate) const TX: u8 = 0x12;
pub(crate) const KEPT: u8 = 0x14;
pub(crate) const TX_PARTS: u8 = 0x18;
pub(crate) const PRINTED: u8 = 0x19;

pub(crate) const MYSQL: &str = "SET sql_mode = ''";

pub(crate) struct Scratch(PathBuf);

impl Scratch {
    pub(crate) fn new(label: &str) -> Self {
        let p = std::env::temp_dir().join("spg-tests").join(format!(
            "spg-session-replay-{label}-{}-{}",
            crate::common::unique_nanos(),
            std::process::id()
        ));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }

    pub(crate) fn db(&self) -> PathBuf {
        self.0.join("d.db")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn wal_of(db: &Path) -> PathBuf {
    let mut name = db.file_name().unwrap().to_os_string();
    name.push(".wal");
    db.with_file_name(name)
}

pub(crate) fn open(db: &Path) -> Database {
    let mut d = Database::open_path(db).unwrap();
    d.set_checkpoint_threshold_bytes(u64::MAX);
    d
}

/// Each record of the log at `db`, its type and payload, in order.
pub(crate) fn records(db: &Path) -> Vec<(u8, Vec<u8>)> {
    let mut out = Vec::new();
    for chunk in sorted_wal_chunks(&wal_of(db)).unwrap() {
        let bytes = std::fs::read(chunk).unwrap();
        for r in parse_wal_records(&bytes).unwrap() {
            out.push((r.type_byte, r.sql.to_vec()));
        }
    }
    out
}

pub(crate) fn types(db: &Path) -> Vec<u8> {
    records(db).into_iter().map(|(t, _)| t).collect()
}

/// The log holds a record of each type in `want`.
pub(crate) fn assert_logged(db: &Path, want: &[u8]) {
    let t = types(db);
    for w in want {
        assert!(t.contains(w), "no {w:#04x} record in {t:02x?}");
    }
}

pub(crate) fn quarantined(db: &Path) -> usize {
    std::fs::read_dir(wal_of(db))
        .unwrap()
        .filter(|e| {
            let name = e.as_ref().unwrap().file_name();
            name.to_string_lossy().starts_with("quarantine-")
        })
        .count()
}

/// The rows of `sql`, as text, one line each.
pub(crate) fn read(db: &mut Database, sql: &str) -> String {
    let rows = db.query(sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    rows.iter()
        .map(|r| {
            r.iter()
                .map(|v| match v {
                    Value::Null => "NULL".to_string(),
                    v => spg_engine::eval::value_to_text(v),
                })
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Run `statements`, in a block where they open one (asserting it is
/// still open at its COMMIT).
pub(crate) fn run(db: &mut Database, statements: &[&str]) {
    for s in statements {
        if s.eq_ignore_ascii_case("COMMIT") {
            assert!(db.engine().in_transaction(), "no block open at {s}");
        }
        db.execute(s).unwrap_or_else(|e| panic!("{s}: {e}"));
    }
}

/// Crash `d`, open again, and answer `reads` the same as before, with
/// nothing quarantined; the answers before the crash are `want`.
pub(crate) fn crash_reads_the_same(mut d: Database, db: &Path, reads: &[&str], want: &[&str]) {
    let before: Vec<String> = reads.iter().map(|r| read(&mut d, r)).collect();
    assert_eq!(before, want, "before the crash");
    d.simulate_crash();
    Database::force_unlock(db).unwrap();
    let mut d = open(db);
    let after: Vec<String> = reads.iter().map(|r| read(&mut d, r)).collect();
    assert_eq!(after, before, "after the crash");
    assert_eq!(quarantined(db), 0, "statements were quarantined");
}

/// `statements` from a fresh database, the log holding `logged`, and the
/// same answers to `reads` after a crash.
fn case(label: &str, statements: &[&str], logged: &[u8], reads: &[&str], want: &[&str]) {
    let s = Scratch::new(label);
    let db = s.db();
    let mut d = open(&db);
    run(&mut d, statements);
    assert_logged(&db, logged);
    crash_reads_the_same(d, &db, reads, want);
}

const K: &str = "CREATE TABLE k (a int, s varchar(3))";
const SEED: &str = "INSERT INTO k VALUES (1, 'o')";
const KS: &str = "SELECT a, s FROM k ORDER BY a";

#[test]
fn a_keyless_update_or_delete_of_a_mysql_session_reads_the_same_after_a_crash() {
    let logged = [SESSION, TEXT];
    for (label, write, want) in [
        ("u1", "UPDATE k SET s = 'toolong'", "1|too"),
        ("u2", r"UPDATE k SET s = 'a\'b'", "1|a'b"),
        ("u4", r#"UPDATE k SET s = "dq""#, "1|dq"),
        ("d1", r#"DELETE FROM k WHERE s = "o""#, ""),
    ] {
        case(label, &[K, SEED, MYSQL, write], &logged, &[KS], &[want]);
    }
    let serial = "CREATE TABLE k (a serial, s varchar(3))";
    let insert = "INSERT INTO k (s) VALUES ('toolong')";
    case("ser", &[serial, MYSQL, insert], &logged, &[KS], &["1|too"]);
}

#[test]
fn a_transaction_of_a_mysql_session_reads_the_same_after_a_crash() {
    let p = "CREATE TABLE p (a int PRIMARY KEY, s varchar(3))";
    let statements = [
        p,
        MYSQL,
        "BEGIN",
        "INSERT INTO p VALUES (1, 'toolong')",
        "COMMIT",
    ];
    let reads = ["SELECT a, s FROM p"];
    case("r5", &statements, &[SESSION, TX], &reads, &["1|too"]);
}

#[test]
fn an_escaped_quote_and_a_semicolon_stay_one_statement() {
    let u3 = r"UPDATE k SET s = 'x\';y'";
    let u8 = r#"UPDATE k SET s = "x\";y""#;
    case(
        "u3",
        &[K, SEED, MYSQL, u3],
        &[SESSION, TEXT],
        &[KS],
        &["1|x';"],
    );
    case(
        "u8",
        &[K, SEED, MYSQL, u8],
        &[SESSION, TEXT],
        &[KS],
        &["1|x\";"],
    );
    let t3 = r"INSERT INTO k VALUES (3, 'x\';y')";
    let t8 = r#"INSERT INTO k VALUES (5, "x\";y")"#;
    let block = |w| [K, MYSQL, "BEGIN", w, "COMMIT"];
    case("t3", &block(t3), &[SESSION, TX], &[KS], &["3|x';"]);
    case("t8", &block(t8), &[SESSION, TX], &[KS], &["5|x\";"]);
}

/// Bring the settings counters of sessions 0 and 1 to the same number,
/// changing neither image.
fn same_counter(d: &mut Database) {
    let count = |d: &mut Database, id| {
        d.engine_mut().set_current_session(id);
        d.engine().session_settings_gen()
    };
    loop {
        let (a, b) = (count(d, 0), count(d, 1));
        if a == b {
            break;
        }
        let behind = u32::from(a > b);
        d.engine_mut().set_current_session(behind);
        let image = d.engine().session_image();
        d.engine_mut().restore_session_image(&image);
    }
    d.engine_mut().set_current_session(0);
}

#[test]
fn two_interleaved_sessions_each_replay_in_their_own() {
    let s = Scratch::new("interleaved");
    let db = s.db();
    let mut d = open(&db);
    run(&mut d, &["CREATE TABLE k (a int, s varchar(5))"]);
    run(&mut d, &["INSERT INTO k VALUES (1, 'o'), (2, 'o')"]);
    d.engine_mut().set_current_session(1);
    run(&mut d, &[MYSQL]);
    same_counter(&mut d);
    let counter = |d: &mut Database, id| {
        d.engine_mut().set_current_session(id);
        d.engine().session_settings_gen()
    };
    assert_eq!(counter(&mut d, 0), counter(&mut d, 1));
    for _ in 0..2 {
        d.engine_mut().set_current_session(0);
        run(&mut d, &[r"UPDATE k SET s = 'ab\\' WHERE a = 1"]);
        d.engine_mut().set_current_session(1);
        run(&mut d, &[r#"UPDATE k SET s = "dq" WHERE a = 2"#]);
    }
    d.engine_mut().set_current_session(0);
    assert_logged(&db, &[SESSION, TEXT]);
    crash_reads_the_same(d, &db, &[KS], &["1|ab\\\\\n2|dq"]);
}

#[test]
fn a_set_inside_a_transaction_does_not_reach_later_records() {
    let s = Scratch::new("r7");
    let db = s.db();
    let mut d = open(&db);
    run(&mut d, &["CREATE TABLE k (a int, s varchar(5))", SEED]);
    d.engine_mut().set_current_session(1);
    run(
        &mut d,
        &["BEGIN", MYSQL, "INSERT INTO k VALUES (7, 'x')", "COMMIT"],
    );
    d.engine_mut().set_current_session(0);
    run(&mut d, &[r"UPDATE k SET s = 'a\\' WHERE a = 1"]);
    assert_logged(&db, &[TX_PARTS, TEXT]);
    crash_reads_the_same(d, &db, &[KS], &["1|a\\\\\n7|x"]);
}

const IN_SCHEMA: &str = "SELECT schemaname || '.' || tablename FROM pg_tables \
     WHERE tablename IN ('ts', 't', 'u', 't2') ORDER BY tablename";

#[test]
fn a_search_path_set_outside_a_transaction_is_replayed() {
    let statements = [
        "CREATE SCHEMA s1",
        "SET search_path = s1",
        "CREATE TABLE ts (a int)",
    ];
    case(
        "r6",
        &statements,
        &[SESSION, TEXT],
        &[IN_SCHEMA],
        &["s1.ts"],
    );
}

#[test]
fn a_chained_transaction_is_logged_in_its_own_session() {
    let statements = [
        "CREATE SCHEMA s1",
        "BEGIN",
        "SET search_path = s1",
        "COMMIT AND CHAIN",
        "CREATE TABLE t (a int)",
        "COMMIT",
        "SET search_path = public",
        "BEGIN",
        "SET search_path = s1",
        "ROLLBACK AND CHAIN",
        "CREATE TABLE u (a int)",
        "COMMIT",
    ];
    case(
        "chain",
        &statements,
        &[SESSION, TX],
        &[IN_SCHEMA],
        &["s1.t\npublic.u"],
    );
}

#[test]
fn a_set_undone_from_the_script_but_kept_by_the_session_is_replayed() {
    let p = "CREATE TABLE p (a int PRIMARY KEY, s varchar(3))";
    let tail = [
        "SAVEPOINT a",
        MYSQL,
        "ROLLBACK TO a",
        "INSERT INTO p VALUES (1, 'toolong')",
    ];
    let reads = ["SELECT a, s FROM p ORDER BY a"];
    let mut first = vec![p, "BEGIN"];
    first.extend(tail);
    first.push("COMMIT");
    case("emptied", &first, &[SESSION, TX], &reads, &["1|too"]);
    let mut second = vec![p, "BEGIN", "INSERT INTO p VALUES (0, 'ab')"];
    second.extend(tail);
    second.push("COMMIT");
    case("parts", &second, &[TX_PARTS], &reads, &["0|ab\n1|too"]);
}

#[test]
fn a_local_setting_reaches_the_statements_after_it() {
    let r9 = ["CREATE SCHEMA s1", "BEGIN", "SET LOCAL search_path = s1"];
    let r9 = [&r9[..], &["CREATE TABLE t (a int)", "COMMIT"]].concat();
    case("r9", &r9, &[TX_PARTS], &[IN_SCHEMA], &["s1.t"]);
    let set_config = [
        "CREATE SCHEMA s1",
        "BEGIN",
        "SELECT set_config('search_path', 's1', true)",
        "CREATE TABLE t2 (a int)",
        "COMMIT",
    ];
    case(
        "set-config",
        &set_config,
        &[SESSION, TX],
        &[IN_SCHEMA],
        &["s1.t2"],
    );
}

/// A MySQL session's `foreign_key_checks = 0` inside a block lets a table
/// name a parent created after it (the CREATE commits the block, as
/// MySQL's DDL does); replayed, the same.
#[test]
fn a_transaction_keeps_foreign_key_checks_across_parts() {
    let statements = [
        MYSQL,
        "BEGIN",
        "SET foreign_key_checks = 0",
        "CREATE TABLE child (a int, FOREIGN KEY (a) REFERENCES parent (a))",
        "CREATE TABLE parent (a int PRIMARY KEY)",
        "SET foreign_key_checks = 1",
    ];
    let reads = [
        "SELECT string_agg(tablename, ',' ORDER BY tablename) FROM pg_tables \
                  WHERE tablename IN ('child', 'parent')",
    ];
    case("fk", &statements, &[SESSION], &reads, &["child,parent"]);
}

#[test]
fn a_failed_call_that_kept_a_commit_replays_in_its_session() {
    let s = Scratch::new("kept");
    let db = s.db();
    let mut d = open(&db);
    run(
        &mut d,
        &[
            "CREATE SCHEMA s1",
            "CREATE PROCEDURE pr() LANGUAGE plpgsql AS $$ BEGIN \
             CREATE TABLE ts (a int); COMMIT; RAISE EXCEPTION 'late'; END $$",
            "SET search_path = s1",
        ],
    );
    assert!(d.execute("CALL public.pr()").is_err());
    assert_logged(&db, &[SESSION, KEPT]);
    crash_reads_the_same(d, &db, &[IN_SCHEMA], &["s1.ts"]);
}

/// The answers to `reads` of a point-in-time restore of the log at `db`,
/// and of a revert to its end.
pub(crate) fn restored(db: &Path, reads: &[&str]) -> [Vec<String>; 2] {
    let empty = Database::open_in_memory().snapshot();
    let (mut r, report) = Database::restore_from_wal(&empty, &wal_of(db), &|_, _| true).unwrap();
    assert!(report.quarantined.is_empty(), "{:?}", report.quarantined);
    let a = reads.iter().map(|q| read(&mut r, q)).collect();
    let out = db.with_file_name("reverted.db");
    revert_wal_to_seq(wal_of(db), u64::MAX, &out).unwrap();
    let mut v = Database::restore(&std::fs::read(&out).unwrap()).unwrap();
    let b = reads.iter().map(|q| read(&mut v, q)).collect();
    [a, b]
}

#[test]
fn a_restore_to_a_point_replays_in_the_session() {
    let s = Scratch::new("pitr-u1");
    let db = s.db();
    let mut d = open(&db);
    run(&mut d, &[K, SEED, MYSQL, "UPDATE k SET s = 'toolong'"]);
    d.simulate_crash();
    let want = vec!["1|too".to_string()];
    assert_eq!(restored(&db, &[KS]), [want.clone(), want]);

    let s = Scratch::new("pitr-r7");
    let db = s.db();
    let mut d = open(&db);
    run(&mut d, &["CREATE TABLE k (a int, s varchar(5))", SEED]);
    d.engine_mut().set_current_session(1);
    run(
        &mut d,
        &["BEGIN", MYSQL, "INSERT INTO k VALUES (7, 'x')", "COMMIT"],
    );
    d.engine_mut().set_current_session(0);
    run(&mut d, &[r"UPDATE k SET s = 'a\\' WHERE a = 1"]);
    d.simulate_crash();
    let want = vec!["1|a\\\\\n7|x".to_string()];
    assert_eq!(restored(&db, &[KS]), [want.clone(), want]);

    crate::e2e_mysql_printed_replay_920::restored_printed();
}
