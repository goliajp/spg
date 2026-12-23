//! Which release recovery takes a run for, by the records in front of its
//! statements. A log that begins mid-run — a promoted follower's, past its
//! primary's `RUN_START` and `VERSION` — is still this release's when it
//! holds a record no older release writes.

use spg_engine::{Engine, SessionImage};

use super::{WAL_V3_TYPE_NUMBERING, Writer, refuse_followed, version_record};
use crate::wal::{
    WAL_V3_TYPE_AUTO_COMMIT_SQL, encode_durability_marker, encode_wal_record, encode_wal_v3_record,
};
use crate::wal_session::{
    ReplayState, encode_run_start, encode_session_open, encode_session_prefix,
};

/// Replay `log` as recovery does a server's own log, on an engine where
/// `num_nulls(int, int)` is also a user function; the row it inserted.
fn replayed(log: &[u8]) -> String {
    let mut engine = Engine::new();
    for sql in [
        "CREATE FUNCTION num_nulls(a int, b int) RETURNS int LANGUAGE sql AS 'SELECT 42'",
        "CREATE TABLE t (v int)",
    ] {
        engine.execute(sql).expect("setup");
    }
    let mut state = ReplayState::default();
    state.writer = Writer::tracked();
    let mut cur = 0;
    while let Some(rec) = crate::wal::next_record(&log[cur..]).expect("record") {
        match rec.tag {
            Some(tag) => {
                crate::wal::dispatch_v3_record(tag, rec.payload, cur, &mut engine, &mut state)
                    .expect("dispatch");
            }
            None => {
                let sql = core::str::from_utf8(rec.payload).expect("utf8");
                state.apply(&mut engine, sql, cur, false).expect("apply");
            }
        }
        cur += rec.len;
    }
    state.finish(&mut engine);
    match engine.execute("SELECT v FROM t").expect("select") {
        spg_engine::QueryResult::Rows { rows, .. } => format!("{:?}", rows[0].values[0]),
        other => panic!("{other:?}"),
    }
}

fn insert() -> Vec<u8> {
    encode_wal_record("INSERT INTO t VALUES (num_nulls(1, 2))").expect("sql")
}

/// The measure itself: with nothing in front, the statement is an older
/// release's, and the call goes to the built-in, as it went there.
#[test]
fn a_statement_with_nothing_in_front_is_an_older_releases() {
    assert_eq!(replayed(&insert()), "Int(0)");
}

#[test]
fn a_statement_behind_a_session_prefix_is_this_releases() {
    let mut log = encode_session_prefix(2, false).expect("prefix");
    log.extend(insert());
    assert_eq!(replayed(&log), "Int(42)");
}

#[test]
fn a_run_start_makes_the_run_this_releases() {
    let mut log = encode_run_start().expect("run start");
    log.extend(insert());
    assert_eq!(replayed(&log), "Int(42)");
}

#[test]
fn a_version_record_makes_what_follows_this_releases() {
    let mut log = version_record().expect("version");
    log.extend(insert());
    assert_eq!(replayed(&log), "Int(42)");
}

/// Whether a follower is refused whose log file is `front` and then `rest`,
/// the baseline between them.
fn refused(front: &[u8], rest: &[u8]) -> bool {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("spg-followed-{}-{n}.wal", std::process::id()));
    std::fs::write(&path, [front, rest].concat()).expect("log");
    let answer = refuse_followed(rest, &path);
    std::fs::remove_file(&path).expect("remove");
    answer.is_err()
}

/// A log this release starts.
fn numbered() -> Vec<u8> {
    let mut log = encode_wal_v3_record(WAL_V3_TYPE_NUMBERING, &[]).expect("numbering");
    log.extend(encode_run_start().expect("run start"));
    log
}

/// What 9.1.0 starts a log with: a statement without a kind, or with one.
fn older() -> [Vec<u8>; 2] {
    let sql = b"INSERT INTO t VALUES (1)";
    [
        insert(),
        encode_wal_v3_record(WAL_V3_TYPE_AUTO_COMMIT_SQL, sql).expect("sql"),
    ]
}

/// This release's session records, 0x06 and 0x07.
fn sessions() -> [Vec<u8>; 2] {
    let open = encode_session_open(2, &SessionImage::default()).expect("open");
    let prefix = encode_session_prefix(2, false).expect("prefix");
    assert_eq!((open[8], prefix[8]), (0x06, 0x07));
    [open, prefix]
}

#[test]
fn a_followers_log_of_this_release_is_replayed_from_any_record() {
    let marker = encode_durability_marker(18).expect("marker");
    assert_eq!(marker[8], 0x02);
    assert!(!refused(&numbered(), &marker));
    for rest in sessions() {
        assert!(!refused(&numbered(), &rest), "{:#x}", rest[8]);
    }
}

#[test]
fn a_followers_log_with_older_records_left_is_refused() {
    for log in older() {
        assert!(refused(&[], &log), "{log:?}");
        assert!(refused(&log, &log), "{log:?}");
    }
}

#[test]
fn a_followers_log_with_older_records_in_front_of_the_baseline_only_is_replayed() {
    let [_, prefix] = sessions();
    for front in older() {
        for rest in [&[][..], &[0; 64], &prefix] {
            assert!(!refused(&front, rest), "{front:?} {rest:?}");
        }
    }
}
