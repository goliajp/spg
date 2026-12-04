//! Which release recovery takes a run for, by the records in front of its
//! statements. A log that begins mid-run — a promoted follower's, past its
//! primary's `RUN_START` and `VERSION` — is still this release's when it
//! holds a record no older release writes.

use spg_engine::Engine;

use super::{Writer, version_record};
use crate::wal::encode_wal_record;
use crate::wal_session::{ReplayState, encode_run_start, encode_session_prefix};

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
