//! A follower stopped at any point has each of its primary's rows once.

use std::io::{Read, Result, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command};
use std::time::Duration;

use crate::common::{ChildGuard, ServerAddrs, ServerBuilder, wait_until};
use crate::e2e_table_locks_920::{connect, q, unique_dir};

fn started(dir: &Path, env: &[(&str, &str)]) -> (ChildGuard, TcpStream, ServerAddrs) {
    let mut b = ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .with_repl();
    for (k, v) in env {
        b = b.env(*k, *v);
    }
    let (child, addrs) = b.spawn();
    let s = connect(addrs.pgwire.as_ref().unwrap());
    (ChildGuard(child), s, addrs)
}

/// Whether the process ended at the point it was told to.
fn stopped_there(child: &mut Child) -> bool {
    let mut code = None;
    wait_until(Duration::from_secs(20), || {
        code = child.try_wait().unwrap();
        code.is_some()
    }) && code.unwrap().code() == Some(86)
}

/// The ids of `t`, once `last` is among them.
fn ids_with(s: &mut TcpStream, last: i32) -> String {
    let sql = "SELECT string_agg(id::text, ',' ORDER BY id) FROM t";
    let mut ids = String::new();
    let there = wait_until(Duration::from_secs(20), || {
        ids = q(s, sql).map_or_else(|e| e, |r| r.concat());
        ids.split(',').any(|id| id == last.to_string())
    });
    assert!(there, "no row {last}: {ids}");
    ids
}

#[test]
fn a_follower_stopped_in_front_of_its_position_has_each_row_once() {
    let (primary, dir) = (unique_dir(), unique_dir());
    let (_primary, mut p, addrs) = started(&primary, &[]);
    let of = addrs.repl.unwrap();
    q(&mut p, "CREATE TABLE t (id int PRIMARY KEY)").unwrap();
    q(&mut p, "INSERT INTO t VALUES (1)").unwrap();

    // the copy has row 1, so the first frame after it brings row 2
    let exit = ("SPG_CHAOS_FOLLOWER_EXIT_AT", "applied:1");
    let (mut child, mut s, _) = started(&dir, &[("SPG_FOLLOW_OF", &of), exit]);
    assert_eq!(ids_with(&mut s, 1), "1");
    q(&mut p, "INSERT INTO t VALUES (2)").unwrap();
    assert!(stopped_there(&mut child.0));

    let (_child, mut s, _) = started(&dir, &[("SPG_FOLLOW_OF", &of)]);
    q(&mut p, "INSERT INTO t VALUES (3)").unwrap();
    assert_eq!(ids_with(&mut s, 3), "1,2,3");
}

#[test]
fn a_first_copy_stopped_in_front_of_its_position_is_made_again() {
    for place in ["reset:1", "installed:1"] {
        let (primary, dir) = (unique_dir(), unique_dir());
        let (_primary, mut p, addrs) = started(&primary, &[]);
        let of = addrs.repl.unwrap();
        q(&mut p, "CREATE TABLE t (id int PRIMARY KEY)").unwrap();
        q(&mut p, "INSERT INTO t VALUES (1)").unwrap();

        // it may stop before it has said where it listens
        let mut child = Command::new(env!("CARGO_BIN_EXE_spg-server"))
            .arg("127.0.0.1:0")
            .arg(dir.join("d.spgdb"))
            .arg("-")
            .arg(dir.join("d.wal"))
            .env("SPG_FOLLOW_OF", &of)
            .env("SPG_CHAOS_FOLLOWER_EXIT_AT", place)
            .spawn()
            .map(ChildGuard)
            .unwrap();
        assert!(stopped_there(&mut child.0), "{place}");

        let (_child, mut s, _) = started(&dir, &[("SPG_FOLLOW_OF", &of)]);
        q(&mut p, "INSERT INTO t VALUES (2)").unwrap();
        assert_eq!(ids_with(&mut s, 2), "1,2", "{place}");
    }
}

/// The bytes one side sent, passed on to the other.
fn pass(from: &mut TcpStream, to: &mut TcpStream, len: u64) -> Result<Vec<u8>> {
    let mut bytes = vec![0; usize::try_from(len).unwrap()];
    from.read_exact(&mut bytes)?;
    to.write_all(&bytes)?;
    Ok(bytes)
}

fn pass_counted(from: &mut TcpStream, to: &mut TcpStream) -> Result<u64> {
    let len = u64::from_le_bytes(pass(from, to, 8)?.try_into().unwrap());
    pass(from, to, len)?;
    Ok(len)
}

/// What happens to the first frame of 4096 bytes on its way.
#[derive(Clone, Copy, PartialEq)]
enum Harm {
    None,
    /// the connection ends behind it
    Cut,
    /// its last bit arrives flipped
    Flip,
}

/// One follower's connection to `primary`.
fn relay(mut follower: TcpStream, primary: &str, harm: Harm) -> Result<()> {
    let mut primary = TcpStream::connect(primary)?;
    pass(&mut follower, &mut primary, 16)?;
    if pass_counted(&mut primary, &mut follower)? > 0 {
        pass(&mut primary, &mut follower, 8)?;
        pass_counted(&mut primary, &mut follower)?;
    }
    loop {
        let header = pass(&mut primary, &mut follower, 5)?;
        let len = u32::from_le_bytes(header[1..].try_into().unwrap());
        let hit = harm != Harm::None && header[0] == 0 && len == 4096;
        let mut bytes = vec![0; len as usize];
        primary.read_exact(&mut bytes)?;
        if hit && harm == Harm::Flip {
            bytes[4095] ^= 1;
        }
        follower.write_all(&bytes)?;
        if hit && harm == Harm::Cut {
            return Ok(());
        }
    }
}

#[test]
fn a_connection_broken_inside_a_record_leaves_a_log_that_replays() {
    harmed_once_then_restarted(Harm::Cut);
}

#[test]
fn a_record_damaged_on_its_way_is_not_logged() {
    harmed_once_then_restarted(Harm::Flip);
}

fn harmed_once_then_restarted(first: Harm) {
    let (primary, dir) = (unique_dir(), unique_dir());
    let (_primary, mut p, addrs) = started(&primary, &[]);
    let to = addrs.repl.unwrap();
    q(&mut p, "CREATE TABLE t (id int PRIMARY KEY, s text)").unwrap();
    q(&mut p, "INSERT INTO t VALUES (1)").unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let of = listener.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        let mut harm = first;
        for follower in listener.incoming().flatten() {
            let _ = relay(follower, &to, harm);
            harm = Harm::None;
        }
    });
    let (child, mut s, _) = started(&dir, &[("SPG_FOLLOW_OF", &of)]);
    assert_eq!(ids_with(&mut s, 1), "1");
    // md5 of each number: a value the log cannot make shorter than a frame
    let long =
        "INSERT INTO t SELECT 2, string_agg(md5(i::text), '') FROM generate_series(1, 400) i";
    q(&mut p, long).unwrap();
    assert_eq!(ids_with(&mut s, 2), "1,2");
    q(&mut p, "INSERT INTO t VALUES (3)").unwrap();
    assert_eq!(ids_with(&mut s, 3), "1,2,3");
    drop((child, s));

    let (_child, mut s, _) = started(&dir, &[("SPG_FOLLOW_OF", &of)]);
    q(&mut p, "INSERT INTO t VALUES (4)").unwrap();
    assert_eq!(ids_with(&mut s, 4), "1,2,3,4");
}
