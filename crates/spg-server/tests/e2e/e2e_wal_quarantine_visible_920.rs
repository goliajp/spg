//! 9.2.0 — a record crash recovery quarantines can be seen afterwards.
//!
//! Recovery that meets a statement the engine refuses (here a duplicate
//! key) skips it and starts anyway. That stays; but it used to leave one
//! stderr line and nothing else, so committed data could go missing with
//! no trace a client could read. `spg_wal_quarantine` now lists each
//! quarantined record with its offset in the WAL file, and the start logs
//! how many there were, 0 included. Its statement text and error are
//! hidden from a role without the privileges of `pg_read_all_stats`, as
//! `pg_stat_activity` hides another role's query.

use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::common::ChildGuard;
use crate::e2e_drop_column_920::one;
use crate::e2e_mysqlwire_query::{auth_open_mode, query_rows};
use crate::e2e_scram_client::try_scram_login;
use crate::e2e_table_locks_920::{connect, unique_dir};

/// A v3 record of type `tag`, as this release logs one.
fn v3_record(tag: u8, payload: &[u8]) -> Vec<u8> {
    let mut body = vec![tag];
    body.extend_from_slice(payload);
    let mut rec = (u32::try_from(payload.len()).unwrap() | 0xC000_0000)
        .to_le_bytes()
        .to_vec();
    rec.extend_from_slice(&spg_crypto::crc32::crc32(&body).to_le_bytes());
    rec.extend_from_slice(&body);
    rec
}

/// A v3 auto-commit SQL record.
fn sql_record(sql: &str) -> Vec<u8> {
    v3_record(0x01, sql.as_bytes())
}

/// A subscription's unit `records`, as a subscriber logs what it applied:
/// the subscription's name, the publisher's position, then the records.
/// Also where the records start in the frame.
fn subscription_unit(name: &str, records: &[u8]) -> (Vec<u8>, usize) {
    let mut payload = u16::try_from(name.len()).unwrap().to_le_bytes().to_vec();
    payload.extend_from_slice(name.as_bytes());
    payload.extend_from_slice(&7u64.to_le_bytes());
    let at = 9 + payload.len();
    payload.extend_from_slice(records);
    (v3_record(0x0C, &payload), at)
}

/// Where the first v3 frame of type `tag` starts in `frames`; a v2 frame
/// (8-byte header, no type) is stepped over.
fn frame_of(frames: &[u8], tag: u8) -> usize {
    let mut at = 0;
    loop {
        let raw = u32::from_le_bytes(frames[at..at + 4].try_into().unwrap());
        assert_ne!(raw & 0x8000_0000, 0, "a v2 or v3 frame at {at}");
        let v3 = raw & 0x4000_0000 != 0;
        if v3 && frames[at + 8] == tag {
            return at;
        }
        at += if v3 {
            9 + (raw & 0x3FFF_FFFF) as usize
        } else {
            8 + (raw & 0x7FFF_FFFF) as usize
        };
    }
}

/// A server on `dir` whose stderr goes to `log`, once it listens on both
/// wires: the server, its pg-wire address and its MySQL-wire address.
pub(crate) fn start_logged(
    dir: &Path,
    log: &Path,
    env: &[(&str, &str)],
) -> (ChildGuard, String, String) {
    let child = Command::new(env!("CARGO_BIN_EXE_spg-server"))
        .envs(env.iter().copied())
        .arg("127.0.0.1:0")
        .arg(dir.join("d.spgdb"))
        .arg("-")
        .arg(dir.join("d.wal"))
        .env("SPG_PG_ADDR", "127.0.0.1:0")
        .env("SPG_MYSQLWIRE_ADDR", "127.0.0.1:0")
        .env("SPG_LC_COLLATE", crate::common::panel_collation())
        .env_remove("SPG_PASSWORD")
        .env_remove("SPG_ADMIN_PASSWORD")
        .env_remove("TZ")
        .stdout(Stdio::null())
        .stderr(Stdio::from(File::create(log).unwrap()))
        .spawn()
        .unwrap();
    let mut child = ChildGuard(child);
    let addr = |text: &str, marker: &str| {
        let at = text.find(marker)? + marker.len();
        let tail = &text[at..];
        Some(tail[..tail.find([' ', '\n'])?].to_string())
    };
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let text = std::fs::read_to_string(log).unwrap();
        if let (Some(pg), Some(my)) = (
            addr(&text, "pg-wire listening on "),
            addr(&text, "mysql-wire listening on "),
        ) {
            return (child, pg, my);
        }
        assert!(
            child.0.try_wait().unwrap().is_none(),
            "server exited: {text}"
        );
        assert!(Instant::now() < deadline, "server did not listen: {text}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub(crate) fn startup_line(log: &Path) -> String {
    let text = std::fs::read_to_string(log).unwrap();
    let lines: Vec<&str> = text
        .lines()
        .filter(|l| l.contains("WAL recovery quarantined"))
        .collect();
    assert_eq!(lines.len(), 1, "{text}");
    lines[0].to_string()
}

#[test]
fn e2e_wal_quarantine_visible_920() {
    let dir = unique_dir();
    let wal = dir.join("d.wal");
    // a start that quarantined nothing says 0, and the view is empty
    let log = dir.join("start-1.log");
    // a checkpoint that stops after writing the snapshot, before it starts
    // a new WAL file: the next start skips the file's head, and the offset
    // it reports must still be the record's place in the file
    let chaos = [("SPG_CHAOS_CHECKPOINT_EXIT_AFTER", "2")];
    let (mut child, pg, _) = start_logged(&dir, &log, &chaos);
    assert!(
        startup_line(&log).contains("quarantined 0 record(s)"),
        "{}",
        startup_line(&log)
    );
    let mut s = connect(&pg);
    assert_eq!(one(&mut s, "SELECT count(*) FROM spg_wal_quarantine"), "0");
    one(&mut s, "CREATE TABLE t (a int PRIMARY KEY)");
    one(&mut s, "INSERT INTO t VALUES (1)");
    s.write_all(b"Q\0\0\0\x0fCHECKPOINT\0").unwrap();
    let mut sink = [0u8; 256];
    while matches!(s.read(&mut sink), Ok(n) if n > 0) {}
    assert_eq!(child.0.wait().unwrap().code(), Some(86));
    // a start that names this release in the log past the baseline, killed
    let (mut child, pg, _) = start_logged(&dir, &dir.join("start-2.log"), &[]);
    one(&mut connect(&pg), "INSERT INTO t VALUES (3)");
    // a transaction logged as its rows, on a table dropped after it
    let mut c = connect(&pg);
    one(&mut c, "CREATE TABLE r (a int PRIMARY KEY)");
    let before = crate::common::wal_log_bytes(&wal).len();
    for sql in ["BEGIN", "INSERT INTO r VALUES (7)", "COMMIT"] {
        one(&mut c, sql);
    }
    let tx = crate::common::wal_log_bytes(&wal)[before..].to_vec();
    one(&mut c, "DROP TABLE r");
    child.0.kill().unwrap();
    child.0.wait().unwrap();

    // a duplicate key recovery refuses, and a record after it
    let at = crate::common::wal_log_bytes(&wal).len();
    let mut extra = sql_record("INSERT INTO t VALUES (1)");
    extra.extend_from_slice(&sql_record("INSERT INTO t VALUES (2)"));
    // a duplicate inside a subscription's unit: its offset is its own
    // frame's place in the file, not its place in the unit
    let (unit, inner) = subscription_unit("s1", &sql_record("INSERT INTO t VALUES (3)"));
    let at_unit = at + extra.len() + inner;
    extra.extend_from_slice(&unit);
    // the transaction again, whose rows' table is gone by then
    let at_rows = at + extra.len() + frame_of(&tx, 0x0D);
    extra.extend_from_slice(&tx);
    crate::common::append_to_wal(&wal, &extra);

    let log = dir.join("start-3.log");
    let (_child, pg, my) = start_logged(&dir, &log, &[]);
    let line = startup_line(&log);
    assert!(line.contains("quarantined 3 record(s)"), "{line}");
    let mut s = connect(&pg);
    // recovery itself is unchanged: the duplicates skipped, the rest applied
    assert_eq!(
        one(&mut s, "SELECT string_agg(a::text, ',' ORDER BY a) FROM t"),
        "1,2,3"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(seq || '|' || wal_offset || '|' || kind || '|' \
             || coalesce(statement, '-') || '|' || (wal_file = '{wal}'), ';' ORDER BY seq) \
             FROM spg_wal_quarantine"
                .replace("{wal}", &wal.display().to_string())
                .as_str()
        ),
        format!(
            "1|{at}|statement|INSERT INTO t VALUES (1)|true;\
             2|{at_unit}|statement|INSERT INTO t VALUES (3)|true;\
             3|{at_rows}|transaction|-|true"
        )
    );
    // the error in the engine's words (its Display), which hold what a
    // client running the statement is told
    let error = one(&mut s, "SELECT error FROM spg_wal_quarantine WHERE seq = 1");
    let live = crate::e2e_drop_column_920::err(&mut s, "INSERT INTO t VALUES (1)");
    let told = live.split_once(' ').unwrap().1;
    assert!(error.contains(told), "{error:?} vs {live:?}");
    // the MySQL wire reads the same view (before a role with a password ends open mode)
    let mut m = auth_open_mode(&my);
    assert_eq!(
        query_rows(
            &mut m,
            "select count(*), min(wal_offset) from spg_wal_quarantine"
        ),
        vec![vec![Some("3".to_string()), Some(at.to_string())]]
    );
    // a role without the privileges of pg_read_all_stats sees the rows,
    // not what they say; a superuser and a pg_read_all_stats member do
    for sql in [
        "CREATE ROLE qv LOGIN PASSWORD 'pw'",
        "CREATE ROLE qs LOGIN PASSWORD 'pw'",
        "GRANT pg_read_all_stats TO qs",
        "CREATE ROLE qsu SUPERUSER LOGIN PASSWORD 'pw'",
    ] {
        one(&mut s, sql);
    }
    let seen = |user: &str| {
        one(
            &mut try_scram_login(&pg, user, "pw").unwrap(),
            "SELECT string_agg(coalesce(statement, '-') || '|' || error, ';' ORDER BY seq) \
             FROM spg_wal_quarantine",
        )
    };
    let all = one(
        &mut s,
        "SELECT string_agg(coalesce(statement, '-') || '|' || error, ';' ORDER BY seq) \
         FROM spg_wal_quarantine",
    );
    assert!(all.starts_with("INSERT INTO t VALUES (1)|"), "{all}");
    assert_eq!(seen("qsu"), all);
    assert_eq!(seen("qs"), all);
    let hidden = "<insufficient privilege>";
    assert_eq!(
        seen("qv"),
        format!("{hidden}|{hidden};{hidden}|{hidden};-|{hidden}")
    );
}
