//! What a session of the primary has set holds on the follower for as long
//! as that session lasts, whatever becomes of the follower's log.

use std::fmt::Debug;
use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use crate::common::{ChildGuard, wait_until, wal_log_bytes, wal_records_end};
use crate::e2e_checkpoint_user_920::manifest;
use crate::e2e_follower_position_920::{
    FAIL_AT, Follower, HOLD_AT, Primary, alone, copied, exit_code, held, hold_file, server, stop,
};
use crate::e2e_table_locks_920::{connect, q, unique_dir};

/// Where the tables made in one session of the primary are to be.
fn made(f: &mut Follower, want: &str) {
    let there = "SELECT string_agg(schemaname || '.' || tablename, ' ' ORDER BY tablename) \
         FROM pg_tables WHERE tablename IN ('t1', 't2', 't3')";
    let mut got = Ok(Vec::new());
    let same = wait_until(Duration::from_secs(20), || {
        got = q(&mut f.s, there);
        got == Ok(vec![want.to_string()])
    });
    assert!(same, "{got:?} is not {want}");
}

/// Its log stops being the primary's while a session of the primary has a
/// search path set: what that one creates next goes where it does there.
#[test]
fn a_session_of_the_primary_keeps_its_settings() {
    for way in [
        "checkpoint",
        "a checkpoint cut short",
        "alone",
        "alone, twice",
        "alone, a checkpoint",
    ] {
        let mut p = Primary::new();
        p.run("CREATE SCHEMA s1");
        let mut a = connect(&p.pg);
        let dir = unique_dir();
        let cut = [("SPG_CHAOS_CHECKPOINT_EXIT_AFTER", "3")];
        let short = way == "a checkpoint cut short";
        let mut f = p.follower(&dir, if short { &cut } else { &[] });
        copied(&mut f);
        q(&mut a, "SET search_path = s1").unwrap();
        q(&mut a, "CREATE TABLE t1 (i int)").unwrap();
        made(&mut f, "s1.t1");
        if short {
            f.s.write_all(b"Q\0\0\0\x0fCHECKPOINT\0").unwrap();
            assert_eq!(exit_code(&mut f.child), Some(86));
        } else if way == "checkpoint" {
            q(&mut f.s, "CHECKPOINT").unwrap();
        }
        stop(f);
        if way.starts_with("alone") {
            alone(&dir, "CREATE TABLE mine (i int)");
        }
        match way {
            "alone, twice" => alone(&dir, "DROP TABLE mine"),
            "alone, a checkpoint" => alone(&dir, "CHECKPOINT"),
            _ => {}
        }
        println!("{way}");
        let mut f = p.follower(&dir, &[]);
        q(&mut a, "CREATE TABLE t2 (i int)").unwrap();
        made(&mut f, "s1.t1 s1.t2");
        // and once more, on what the follower has logged itself
        let mut f = p.follower(&stop(f), &[]);
        q(&mut a, "CREATE TABLE t3 (i int)").unwrap();
        made(&mut f, "s1.t1 s1.t2 s1.t3");
    }
}

/// A follower that has a table a session of the primary made in `s1`, that
/// session, and the files once it is stopped.
fn made_in_s1() -> (Primary, TcpStream, PathBuf) {
    let mut p = Primary::new();
    p.run("CREATE SCHEMA s1");
    let mut a = connect(&p.pg);
    let mut f = p.follower(&unique_dir(), &[]);
    copied(&mut f);
    q(&mut a, "SET search_path = s1").unwrap();
    q(&mut a, "CREATE TABLE t1 (i int)").unwrap();
    made(&mut f, "s1.t1");
    (p, a, stop(f))
}

/// Run every case on a thread of its own, and name those that fail.
fn each<T: Debug + Sync>(cases: &[T], run: impl Fn(&T) + Sync) {
    let run = &run;
    let failed: Vec<&T> = std::thread::scope(|s| {
        let running: Vec<_> = cases.iter().map(|c| (c, s.spawn(move || run(c)))).collect();
        let ended = running.into_iter();
        ended
            .filter_map(|(c, r)| r.join().is_err().then_some(c))
            .collect()
    });
    assert!(failed.is_empty(), "{failed:?}");
}

/// Every record in `log`: its tag, which the older kind has not, where it
/// starts, and what is in it.
pub(crate) fn records(log: &[u8]) -> Vec<(Option<u8>, usize, &[u8])> {
    let (mut all, mut cur) = (Vec::new(), 0);
    while let Some(head) = log.get(cur..cur + 4) {
        let raw = u32::from_le_bytes(head.try_into().unwrap());
        assert!(raw >> 31 == 1, "no record at {cur}");
        let tagged = raw >> 30 == 0b11;
        let payload = cur + if tagged { 9 } else { 8 };
        let next = payload + (raw & 0x3FFF_FFFF) as usize;
        all.push((tagged.then(|| log[cur + 8]), cur, &log[payload..next]));
        cur = next;
    }
    all
}

pub(crate) const SESSION: Option<u8> = Some(0x07);
const DURABILITY: Option<u8> = Some(0x02);
const VOLATILE_INPUTS: Option<u8> = Some(0x05);

/// The statement that made `table` in `log`: where the `SESSION` record that
/// says whose it is ends, and where the statement's own starts, behind what
/// it drew from.
fn made_at(log: &[u8], table: &str) -> (usize, usize) {
    let all = records(log);
    let sql = format!("CREATE TABLE {table} ");
    let made = |r: &(_, _, &[u8])| r.2.starts_with(sql.as_bytes());
    let i = all.iter().rposition(made).unwrap();
    let front = all[..i].iter().rposition(|r| r.0 != VOLATILE_INPUTS);
    let session = front.unwrap();
    assert_eq!(all[session].0, SESSION, "{table}");
    (all[session + 1].1, all[i].1)
}

/// The follower's log ends, torn, between the record that says whose the
/// next statement is and that statement: both are sent again.
#[test]
fn a_log_cut_behind_a_session_prefix_gets_the_prefix_again() {
    let mut cases = Vec::new();
    for way in ["following", "alone", "checkpoint"] {
        cases.extend([(way, "whole"), (way, "torn")]);
    }
    each(&cases, |(way, last)| {
        let (mut p, mut a, dir) = made_in_s1();
        let mut f = p.follower(&dir, &[]);
        q(&mut a, "CREATE TABLE t2 (i int)").unwrap();
        made(&mut f, "s1.t1 s1.t2");
        stop(f);
        let (wal, db) = (dir.join("d.wal"), dir.join("d.spgdb"));
        let log = wal_log_bytes(&wal);
        let (behind_session, at) = made_at(&log, "t2");
        // behind it no statement, a durability marker at most
        let behind = &records(&log[at..])[1..];
        assert!(behind.iter().all(|r| r.0 == DURABILITY), "{behind:?}");
        // the log's last record is SESSION, or five bytes of the statement
        let (end, len) = if *last == "whole" {
            (behind_session, behind_session)
        } else {
            (at, at + 5)
        };
        let file = std::fs::OpenOptions::new().write(true).open(&wal).unwrap();
        file.set_len(len as u64).unwrap();
        let cut = std::fs::read(&wal).unwrap();
        assert_eq!((cut.len(), wal_records_end(&cut)), (len, end));

        if *way == "alone" {
            alone(&dir, "CREATE TABLE mine (i int)");
        }
        let hold = hold_file(&dir);
        let at_frame = format!("frame:1:{}", hold.display());
        let checkpoint = *way == "checkpoint";
        let env = [(HOLD_AT, at_frame.as_str())];
        let mut before = std::fs::read(&db).unwrap();
        let mut f = p.follower(&dir, if checkpoint { &env } else { &[] });
        if checkpoint {
            let go_on = held(&hold);
            q(&mut f.s, "CHECKPOINT").unwrap();
            before = std::fs::read(&db).unwrap();
            go_on();
        }
        made(&mut f, "s1.t1 s1.t2");
        // and once more, on what the follower has logged itself
        let mut f = p.follower(&stop(f), &[]);
        made(&mut f, "s1.t1 s1.t2");
        q(&mut a, "CREATE TABLE t3 (i int)").unwrap();
        made(&mut f, "s1.t1 s1.t2 s1.t3");
        if *way == "alone" {
            assert_eq!(
                q(&mut f.s, "SELECT count(*) FROM mine"),
                Ok(vec!["0".into()])
            );
        }
        stop(f);
        assert!(std::fs::read(&db).unwrap() == before, "a copy was taken");
        made_at(&wal_log_bytes(&wal), "t2");
    });
}

const ADMIN: &[(&str, &str)] = &[("SPG_ADMIN_USER", "bench"), ("SPG_ADMIN_PASSWORD", "pw")];

/// A start alone that writes no record saves the database: the next start
/// skips the part of the log that describes the primary's sessions.
#[test]
fn a_start_alone_that_saves_the_database_keeps_the_sessions() {
    const HOME: &[(&str, &str)] = &[("POSTGRES_DB", "home")];
    each(&[vec![ADMIN], vec![HOME], vec![ADMIN, &[]]], |starts| {
        let (mut p, mut a, dir) = made_in_s1();
        for env in starts {
            let (child, _) = server(&dir, env).spawn();
            drop(ChildGuard(child));
        }
        assert!(manifest(&dir).wal_baseline_offset > 0, "nothing was saved");
        let before = std::fs::read(dir.join("d.spgdb")).unwrap();
        // the test's client is let in without its password
        let hba = dir.join("hba.conf");
        std::fs::write(&hba, "host all all 127.0.0.1/32 trust\n").unwrap();
        let env = [("SPG_HBA_FILE", hba.to_str().unwrap())];
        let mut f = p.follower(&dir, &env);
        q(&mut a, "CREATE TABLE t2 (i int)").unwrap();
        made(&mut f, "s1.t1 s1.t2");
        let mut f = p.follower(&stop(f), &env);
        q(&mut a, "CREATE TABLE t3 (i int)").unwrap();
        made(&mut f, "s1.t1 s1.t2 s1.t3");
        stop(f);
        let now = std::fs::read(dir.join("d.spgdb")).unwrap();
        assert!(now == before, "a copy was taken");
    });
}

/// After a start alone the follower checkpoints before it has reached its
/// primary: the sessions kept by the start alone still hold.
#[test]
fn a_checkpoint_in_front_of_the_first_contact_keeps_the_sessions() {
    each(&["wrote", "saved"], |alone_it| {
        let (mut p, mut a, dir) = made_in_s1();
        if *alone_it == "wrote" {
            alone(&dir, "CREATE TABLE mine (i int)");
        } else {
            drop(ChildGuard(server(&dir, ADMIN).spawn().0));
            assert!(manifest(&dir).wal_baseline_offset > 0, "nothing was saved");
        }
        let hba = dir.join("hba.conf");
        std::fs::write(&hba, "host all all 127.0.0.1/32 trust\n").unwrap();
        let hba = ("SPG_HBA_FILE", hba.to_str().unwrap());
        // nobody listens on port 1
        let (child, addrs) = server(&dir, &[("SPG_FOLLOW_OF", "127.0.0.1:1"), hba]).spawn();
        let unreached = ChildGuard(child);
        let mut s = connect(addrs.pgwire.as_ref().unwrap());
        q(&mut s, "CHECKPOINT").unwrap();
        drop((s, unreached));
        let before = std::fs::read(dir.join("d.spgdb")).unwrap();
        let mut f = p.follower(&dir, &[hba]);
        q(&mut a, "CREATE TABLE t2 (i int)").unwrap();
        made(&mut f, "s1.t1 s1.t2");
        let mut f = p.follower(&stop(f), &[hba]);
        q(&mut a, "CREATE TABLE t3 (i int)").unwrap();
        made(&mut f, "s1.t1 s1.t2 s1.t3");
        stop(f);
        let now = std::fs::read(dir.join("d.spgdb")).unwrap();
        assert!(now == before, "a copy was taken");
    });
}

/// Stands between a follower and the replication port `to`, for one
/// connection, and holds back the answer to the handshake: the address,
/// what says the answer is here, and what lets it through.
fn holds_the_answer(to: &str) -> (String, mpsc::Receiver<()>, mpsc::Sender<()>) {
    let to = to.to_string();
    let port = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = port.local_addr().unwrap().to_string();
    let ((here, is_here), (go, may_go)) = (mpsc::channel(), mpsc::channel());
    std::thread::spawn(move || {
        let (mut follower, _) = port.accept().unwrap();
        let mut primary = TcpStream::connect(to).unwrap();
        let (mut handshake, mut answer) = ([0; 16], [0; 8]);
        follower.read_exact(&mut handshake).unwrap();
        primary.write_all(&handshake).unwrap();
        primary.read_exact(&mut answer).unwrap();
        here.send(()).unwrap();
        may_go.recv().unwrap();
        follower.write_all(&answer).unwrap();
        let _ = std::io::copy(&mut primary, &mut follower);
    });
    (addr, is_here, go)
}

/// The answer of its primary reaches a follower in the middle of a
/// checkpoint, which is then cut short: the next start takes a copy.
#[test]
fn an_answer_inside_a_checkpoint_leaves_it_asking_for_a_copy() {
    let (mut p, mut a, dir) = made_in_s1();
    let position = || std::fs::read(dir.join("d.wal.applied_pos")).unwrap();
    let (addr, asked, answer) = holds_the_answer(&p.repl);
    let hold = hold_file(&dir);
    let at = format!("newfile:1:{}", hold.display());
    let env = [("SPG_FOLLOW_OF", addr.as_str()), (HOLD_AT, at.as_str())];
    let (child, addrs) = server(&dir, &env).spawn();
    let child = ChildGuard(child);
    asked.recv_timeout(Duration::from_secs(20)).unwrap();
    let mut s = connect(addrs.pgwire.as_ref().unwrap());
    s.write_all(b"Q\0\0\0\x0fCHECKPOINT\0").unwrap();
    let _held = held(&hold);
    assert_eq!(position(), [0; 8], "the checkpoint has not begun");
    answer.send(()).unwrap();
    // what the answer makes the follower write is there well within this
    wait_until(Duration::from_secs(2), || position() != [0; 8]);
    drop(child);
    let mut f = p.follower(&dir, &[]);
    q(&mut a, "CREATE TABLE t2 (i int)").unwrap();
    made(&mut f, "s1.t1 s1.t2");
}

/// A checkpoint that fails behind its new log leaves no sessions in it: the
/// follower takes a copy before it takes over anything more.
#[test]
fn a_failed_checkpoint_ends_in_a_new_copy() {
    each(&[1, 2], |checkpoints| {
        let (mut p, mut a, dir) = made_in_s1();
        let mut f = p.follower(&dir, &[(FAIL_AT, "newfile:1")]);
        copied(&mut f);
        for _ in 0..*checkpoints {
            let _ = q(&mut f.s, "CHECKPOINT");
        }
        let position = std::fs::read(dir.join("d.wal.applied_pos")).unwrap();
        assert_eq!(position, [0; 8], "the checkpoint did not fail");
        q(&mut a, "CREATE TABLE t2 (i int)").unwrap();
        made(&mut f, "s1.t1 s1.t2");
        let mut f = p.follower(&stop(f), &[]);
        made(&mut f, "s1.t1 s1.t2");
        q(&mut a, "CREATE TABLE t3 (i int)").unwrap();
        made(&mut f, "s1.t1 s1.t2 s1.t3");
    });
}

/// A checkpoint that fails in front of its new log, as often as it is tried,
/// has changed nothing for the follower: it goes on, with no copy.
#[test]
fn a_checkpoint_that_fails_in_front_of_its_new_log_changes_nothing() {
    let cases = ["d.spg", "d.spgdb", "d.wal.next", "d.wal"];
    each(&cases, |blocked| {
        let (mut p, mut a, dir) = made_in_s1();
        alone(&dir, "CREATE TABLE mine (i int)");
        let mut f = p.follower(&dir, &[]);
        q(&mut a, "CREATE TABLE t2 (i int)").unwrap();
        made(&mut f, "s1.t1 s1.t2");
        // something the checkpoint cannot write to or rename over
        let (path, aside) = (dir.join(blocked), dir.join("aside"));
        let there = path.exists();
        if there {
            std::fs::rename(&path, &aside).unwrap();
        }
        if *blocked == "d.spg" {
            std::fs::write(&path, b"").unwrap();
        } else {
            std::fs::create_dir(&path).unwrap();
        }
        for i in 1..=2 {
            assert!(q(&mut f.s, "CHECKPOINT").is_err(), "it did not fail");
            q(&mut a, &format!("INSERT INTO t2 VALUES ({i})")).unwrap();
            let rows = "SELECT string_agg(i::text, ' ' ORDER BY i) FROM s1.t2";
            let want = Ok(vec![if i == 1 { "1" } else { "1 2" }.to_string()]);
            let mut got = Ok(Vec::new());
            let same = wait_until(Duration::from_secs(20), || {
                got = q(&mut f.s, rows);
                got == want
            });
            assert!(same, "{got:?} is not {want:?}");
            let mine = q(&mut f.s, "SELECT count(*) FROM mine");
            assert_eq!(mine, Ok(vec!["0".into()]), "a copy was taken");
        }
        if *blocked == "d.spg" {
            std::fs::remove_file(&path).unwrap();
        } else {
            std::fs::remove_dir(&path).unwrap();
        }
        if there {
            std::fs::rename(&aside, &path).unwrap();
        }
        let mut f = p.follower(&stop(f), &[]);
        q(&mut a, "CREATE TABLE t3 (i int)").unwrap();
        made(&mut f, "s1.t1 s1.t2 s1.t3");
        let twice = q(&mut f.s, "SELECT count(*) FROM s1.t2");
        assert_eq!(twice, Ok(vec!["2".into()]));
    });
}
