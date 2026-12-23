//! The files a 9.1.0 follower left, opened by this release: as a follower,
//! as a primary, by `--replay-only`, and served to a follower and to a
//! subscriber while the log still holds what 9.1.0 wrote.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use crate::common::{ChildGuard, ServerAddrs, ServerBuilder, wait_until};
use crate::e2e_drop_column_920::one;
use crate::e2e_position_upgrade_920::{copied, files};
use crate::e2e_scram_client::scram_login;
use crate::e2e_table_locks_920::{connect, q, unique_dir};

fn server(dir: &Path) -> ServerBuilder {
    ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .with_repl()
}

fn started(b: ServerBuilder) -> (ChildGuard, TcpStream, ServerAddrs) {
    let (child, addrs) = b.spawn();
    let s = connect(addrs.pgwire.as_ref().unwrap());
    (ChildGuard(child), s, addrs)
}

/// What 9.1.0 answered on this follower.
fn answers_as_910(s: &mut TcpStream) {
    for (sql, want) in [
        (
            "SELECT string_agg(n::text, ',' ORDER BY id) FROM r_b",
            "3,4",
        ),
        (
            "SELECT string_agg(n::text, ',' ORDER BY id) FROM r_q",
            "3,4",
        ),
        (
            "SELECT string_agg(n::text, ',' ORDER BY id) FROM r_c",
            "3,4",
        ),
        ("SELECT n FROM d_b WHERE id = 1", "3"),
        (
            "SELECT string_agg(p::text, ',' ORDER BY id) FROM v_b WHERE id < 50",
            "3,4",
        ),
        ("SELECT count(*) FROM ck", "1"),
        ("SELECT count(*) FROM ux", "2"),
        ("SELECT f_b('hello')", "3"),
    ] {
        assert_eq!(one(s, sql), want, "{sql}");
    }
}

/// A start with `more` that ends by itself: whether it succeeded, and what
/// it said.
fn ends(dir: &Path, more: &[&str], env: &[(&str, &str)]) -> (bool, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_spg-server"));
    cmd.arg("127.0.0.1:0")
        .arg(dir.join("d.spgdb"))
        .arg("-")
        .arg(dir.join("d.wal"))
        .args(more)
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().unwrap();
    let ended = wait_until(Duration::from_secs(60), || {
        child.try_wait().unwrap().is_some()
    });
    if !ended {
        child.kill().unwrap();
    }
    let out = child.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(ended, "it runs on: {said}");
    (out.status.success(), said)
}

#[test]
fn a_follower_does_not_start_on_an_older_log() {
    let dir = copied("fol-wal");
    let before = files(&dir);
    let (started_up, said) = ends(&dir, &[], &[("SPG_FOLLOW_OF", "127.0.0.1:1")]);
    assert!(!started_up, "{said}");
    for part in [
        "d.wal was written by a release before 9.2.0",
        "Nothing was changed",
        "make a new base copy",
        "start it once without SPG_FOLLOW_OF and with a database file",
        "Write nothing to it in between",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
    assert!(before == files(&dir), "the files changed");
    let (_child, mut s, _) = started(server(&dir));
    answers_as_910(&mut s);
}

#[test]
fn a_follower_starts_on_an_older_image() {
    let dir = copied("fol-ckpt");
    let (_child, mut s, _) = started(server(&dir).env("SPG_FOLLOW_OF", "127.0.0.1:1"));
    answers_as_910(&mut s);
}

/// The two ways back the refusal names, against the upgraded primary.
#[test]
fn a_follower_comes_back_after_a_start_as_primary_or_a_new_copy() {
    let primary = copied("fol-wal");
    let (_primary, mut p, addrs) = started(server(&primary));
    let of = addrs.repl.unwrap();

    let once = copied("fol-wal");
    let (mut child, mut s, _) = started(server(&once));
    answers_as_910(&mut s);
    q(&mut s, "INSERT INTO t VALUES (50, 'only here')").unwrap();
    stop(&mut child.0);

    let anew: PathBuf = unique_dir();
    q(&mut p, "INSERT INTO d_b (id) VALUES (2)").unwrap();
    for (dir, only_here) in [(&once, "1"), (&anew, "0")] {
        let (_child, mut s, _) = started(server(dir).env("SPG_FOLLOW_OF", &of));
        let arrived = wait_until(Duration::from_secs(20), || {
            q(&mut s, "SELECT n FROM d_b WHERE id = 2").is_ok_and(|r| r == ["3"])
        });
        assert!(arrived, "{dir:?}");
        answers_as_910(&mut s);
        // what was written while it was no follower stays, on it alone
        assert_eq!(
            one(&mut s, "SELECT count(*) FROM t WHERE id = 50"),
            only_here
        );
    }
    assert_eq!(one(&mut p, "SELECT count(*) FROM t WHERE id = 50"), "0");
}

fn stop(child: &mut Child) {
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn replay_only_reads_an_older_log_as_a_start_does() {
    for fixture in ["fol-wal", "pg-wal"] {
        let dir = copied(fixture);
        let before = files(&dir);
        let (passed, said) = ends(&dir, &["--replay-only"], &[]);
        assert!(passed, "{fixture}: {said}");
        assert!(
            !said.to_lowercase().contains("quarantin"),
            "{fixture}: {said}"
        );
        assert!(before == files(&dir), "{fixture}: the files changed");
    }
    // a statement that start stops at stops this too
    let (passed, said) = ends(&copied("srf-view-wal"), &["--replay-only"], &[]);
    assert!(!passed && said.contains("POSITION(("), "{said}");
}

/// Whether the server hangs up on a handshake that begins with `magic`,
/// instead of answering it or waiting for the rest.
fn hangs_up(addr: &str, magic: &[u8; 8]) -> bool {
    let mut s = crate::common::connect_to(addr);
    s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut hello = magic.to_vec();
    hello.extend_from_slice(&0u64.to_le_bytes());
    s.write_all(&hello).unwrap();
    matches!(s.read(&mut [0u8; 8]), Ok(0))
}

/// A server whose error output is kept in `dir`: its addresses there.
struct Heard {
    child: ChildGuard,
    said: PathBuf,
    pg: String,
    repl: String,
}

impl Heard {
    fn start(dir: &Path, db: Option<&str>, env: &[(&str, &str)]) -> Self {
        let said = dir.join("said");
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_spg-server"));
        cmd.arg("127.0.0.1:0")
            .arg(db.map_or_else(|| PathBuf::from("-"), |name| dir.join(name)))
            .arg("-")
            .arg(dir.join("d.wal"))
            .env("SPG_PG_ADDR", "127.0.0.1:0")
            .env("SPG_REPL_ADDR", "127.0.0.1:0")
            .env("SPG_WAL_LEVEL", "logical")
            .envs(env.iter().copied())
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&said).unwrap());
        let child = cmd.spawn().map(ChildGuard).unwrap();
        let (pg, repl) = (String::new(), String::new());
        let mut heard = Self {
            child,
            said,
            pg,
            repl,
        };
        let (pg, repl) = ("pg-wire listening on ", "replication listening on ");
        let up = || heard.address(pg).is_some() && heard.address(repl).is_some();
        assert!(wait_until(Duration::from_secs(60), up), "{}", heard.read());
        (heard.pg, heard.repl) = (heard.address(pg).unwrap(), heard.address(repl).unwrap());
        heard
    }

    fn read(&self) -> String {
        std::fs::read_to_string(&self.said).unwrap()
    }

    fn address(&self, of: &str) -> Option<String> {
        let all = self.read();
        let at = all.find(of)? + of.len();
        let end = all[at..].find([' ', '\n'])?;
        Some(all[at..at + end].to_owned())
    }

    /// A follower and a subscriber are both hung up on, or neither is.
    fn refuses_both(&self) -> bool {
        let refused = [b"SPGREPL\x03", b"SPGSUB\x02\x00"].map(|m| hangs_up(&self.repl, m));
        assert_eq!(refused[0], refused[1], "{}", self.read());
        refused[0]
    }

    fn refusals(&self) -> usize {
        self.read()
            .matches("a follower or subscriber was refused: the log")
            .count()
    }
}

#[test]
fn a_log_with_older_records_is_not_served() {
    let dir = copied("fol-wal");
    let mut server = Heard::start(&dir, Some("d.spgdb"), &[("SPG_REPLAY_UPTO", "0")]);
    assert!(server.refuses_both());
    let said = wait_until(Duration::from_secs(10), || server.refusals() == 2);
    assert!(said, "{}", server.read());
    let said = server.read();
    assert!(said.contains("Run CHECKPOINT on this server"), "{said}");
    let mut s = connect(&server.pg);
    q(&mut s, "CHECKPOINT").unwrap();
    assert!(!server.refuses_both());
    assert_eq!(server.refusals(), 2);
    stop(&mut server.child.0);
}

/// CHECKPOINT is no way on for a server without a database file.
#[test]
fn a_server_with_only_an_older_log_is_told_to_start_with_a_database_file() {
    let dir = copied("fol-wal");
    let mut server = Heard::start(&dir, None, &[]);
    assert!(server.refuses_both());
    let said = wait_until(Duration::from_secs(10), || server.refusals() == 2);
    assert!(said, "{}", server.read());
    let said = server.read();
    assert!(
        said.contains("no database file to checkpoint them into. Start it with one"),
        "{said}"
    );
    assert!(!said.contains("Run CHECKPOINT"), "{said}");
    stop(&mut server.child.0);
    let mut server = Heard::start(&dir, Some("d.spgdb"), &[]);
    answers_as_910(&mut connect(&server.pg));
    assert!(!server.refuses_both(), "{}", server.read());
    stop(&mut server.child.0);
}

/// A start without `SPG_FOLLOW_OF` that creates the admin puts a baseline
/// into the follower's log, and the primary's next record lands there.
#[test]
fn a_follower_starts_again_behind_a_baseline_of_its_own() {
    let (primary, dir) = (unique_dir(), unique_dir());
    let (_primary, mut p, addrs) = started(server(&primary));
    let of = addrs.repl.unwrap();
    q(&mut p, "CREATE TABLE t (id int PRIMARY KEY)").unwrap();
    let start = |follow: bool| {
        let mut b = server(&dir).env("SPG_ADMIN_PASSWORD", "adm-pw");
        if follow {
            b = b.env("SPG_FOLLOW_OF", &of);
        }
        let (child, addrs) = b.spawn();
        let s = scram_login(addrs.pgwire.as_ref().unwrap(), "admin", "adm-pw");
        (ChildGuard(child), s)
    };
    let holds = |s: &mut TcpStream, want: &str| {
        let sql = "SELECT string_agg(id::text, ',' ORDER BY id) FROM t";
        let there = wait_until(Duration::from_secs(20), || {
            q(s, sql).is_ok_and(|r| r == [want])
        });
        assert!(there, "{want}: {:?}", q(s, sql));
    };
    let mut row = |id: i32| q(&mut p, &format!("INSERT INTO t VALUES ({id})")).unwrap();
    row(1);
    // with no admin yet: the first copy would take it away during the login
    let (mut child, mut s, _) = started(server(&dir).env("SPG_FOLLOW_OF", &of));
    holds(&mut s, "1");
    row(2);
    holds(&mut s, "1,2");
    stop(&mut child.0);

    let (mut child, mut s) = start(false);
    holds(&mut s, "1,2");
    stop(&mut child.0);

    let (mut child, mut s) = start(true);
    row(3);
    holds(&mut s, "1,2,3");
    stop(&mut child.0);

    let (_child, mut s) = start(true);
    holds(&mut s, "1,2,3");
    row(4);
    holds(&mut s, "1,2,3,4");
}
