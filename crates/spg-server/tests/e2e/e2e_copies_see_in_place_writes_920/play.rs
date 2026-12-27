//! Plays the scenes of a file, each on servers of its own, in both protocols.
//!
//! ```text
//! # the scene's name
//! 40001 may come at COMMIT        the refusal of a statement that PostgreSQL
//!                                 makes at once may be the block's COMMIT's
//! no follower                     none runs beside: a CHECKPOINT cuts the log
//! setup primary key               t with a key on i, or without: `no key`
//! - CREATE SEQUENCE sq            one more statement of the setup
//! A INSERT INTO t VALUES (4, 4) => INSERT 0 1
//! C UPDATE t SET j = 5 WHERE i = 1 => WAITS
//! C => UPDATE 0                   the answer that was waited for
//! ? SELECT i FROM t => (1) (2)    what a new session reads in every place
//! ! online: SELECT i FROM t: (1)  where SPG differs today, and what it says
//! !extended A COMMIT: ROLLBACK    the same in one protocol only
//! ```
//!
//! The letter is the connection; M is a MySQL connection and N one of the
//! native protocol, `Bx` always speaks the extended protocol and `Bs` never.
//! `<- 5` is the line of a COPY.

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::time::{Duration, Instant};

use super::session::Session;
use crate::common::{self, ChildGuard, ServerAddrs, ServerBuilder};
use crate::e2e_table_locks_920::unique_dir;

/// How long a statement that has to wait is watched.
const WATCHED: Duration = Duration::from_millis(500);

struct Step<'a> {
    who: &'a str,
    sql: &'a str,
    want: &'a str,
}

struct Scene<'a> {
    name: &'a str,
    late_refusal: bool,
    followed: bool,
    setup: Vec<String>,
    steps: Vec<Step<'a>>,
    reads: Vec<(&'a str, &'a str)>,
    /// The protocol, or none for both, and what differs there today.
    known: Vec<(&'a str, &'a str)>,
}

impl<'a> Scene<'a> {
    fn parse(block: &'a str) -> Self {
        let mut lines = block.lines();
        let mut scene = Self {
            name: lines.next().unwrap().strip_prefix("# ").expect("a name"),
            late_refusal: false,
            followed: true,
            setup: Vec::new(),
            steps: Vec::new(),
            reads: Vec::new(),
            known: Vec::new(),
        };
        for line in lines {
            if let Some(key) = line.strip_prefix("setup ") {
                scene.setup = tables(key);
            } else if line == "40001 may come at COMMIT" {
                scene.late_refusal = true;
            } else if line == "no follower" {
                scene.followed = false;
            } else if let Some(sql) = line.strip_prefix("- ") {
                scene.setup.push(sql.into());
            } else if line.starts_with("until ") {
                // what has to be repaired before the `!` lines below it go
            } else if let Some(known) = line.strip_prefix('!') {
                scene.known.push(known.split_once(' ').expect(line));
            } else {
                let (asked, want) = line.rsplit_once("=>").expect(line);
                let (who, sql) = asked.split_once(' ').expect(line);
                let (sql, want) = (sql.trim_end(), want.trim_start());
                if who == "?" {
                    scene.reads.push((sql, want));
                } else {
                    scene.steps.push(Step { who, sql, want });
                }
            }
        }
        assert!(!scene.reads.is_empty(), "{}: nothing is read", scene.name);
        assert!(!scene.steps.is_empty(), "{}: nothing is run", scene.name);
        scene
    }
}

fn tables(key: &str) -> Vec<String> {
    let key = match key {
        "primary key" => " PRIMARY KEY",
        "no key" => "",
        other => panic!("setup {other}"),
    };
    vec![
        format!("CREATE TABLE t (i int{key}, j int)"),
        "CREATE TABLE u (i int PRIMARY KEY, j int)".into(),
        "INSERT INTO t VALUES (1, 1), (2, 2), (3, 3)".into(),
        "INSERT INTO u VALUES (1, 1), (2, 2), (3, 3)".into(),
        "CREATE TABLE o (i int)".into(),
    ]
}

/// Play every scene of `file`; the test fails at the end, naming each scene
/// that differs from PostgreSQL otherwise than its `!` lines say, and how. A
/// scene that gets right is named too: its lines have to go.
pub(crate) fn all(file: &str) {
    let (red, green) = plays(file);
    assert!(
        red.is_empty(),
        "{} of {} plays are not as written\n{}",
        red.len(),
        red.len() + green.len(),
        red.join("\n")
    );
}

/// Each play that is not as its scene says and how, and those that are.
fn plays(file: &str) -> (Vec<String>, Vec<String>) {
    common::cleanup::end_servers_if_broken_off();
    let scenes: Vec<Scene> = file.trim().split("\n\n").map(Scene::parse).collect();
    let (mut red, mut green) = (Vec::new(), Vec::new());
    for scene in &scenes {
        for (protocol, extended) in [("simple", false), ("extended", true)] {
            let told = catch_unwind(AssertUnwindSafe(|| play(scene, extended)));
            let told =
                told.unwrap_or_else(|why| vec![format!("COULD NOT BE PLAYED: {}", text(&*why))]);
            let name = format!("{} [{protocol}]", scene.name);
            let known: Vec<&str> = (scene.known.iter())
                .filter(|(only, _)| only.is_empty() || *only == protocol)
                .map(|(_, differs)| *differs)
                .collect();
            if as_written(&told, &known) {
                green.push(name);
            } else {
                let mut why = told.join("; ");
                if !known.is_empty() {
                    why = format!("{why}; written down: {}", known.join("; "));
                }
                red.push(format!("RED {name}: {why}"));
            }
        }
    }
    (red, green)
}

/// The differences are the known ones: no other, and none of them gone.
fn as_written(told: &[String], known: &[&str]) -> bool {
    let ours = |t: &str| String::from(t.split(", PostgreSQL ").next().unwrap());
    told.iter().map(|t| ours(t)).eq(known.iter().copied())
}

#[test]
fn a_known_difference_that_grows_changes_or_goes_is_told() {
    let known = ["B SELECT f(): () SELECT 1"];
    let null = || String::from("B SELECT f(): () SELECT 1, PostgreSQL (NULL) SELECT 1");
    assert!(as_written(&[null()], &known) && as_written(&[], &[]));
    let back = String::from("online: SELECT i FROM t: (1) (2), PostgreSQL (2)");
    assert!(!as_written(&[null(), back], &known));
    let other = String::from("B SELECT f(): (1) SELECT 1, PostgreSQL (NULL) SELECT 1");
    assert!(!as_written(&[other], &known));
    assert!(!as_written(&[], &known));
}

fn text(why: &(dyn std::any::Any + Send)) -> &str {
    (why.downcast_ref::<String>().map(String::as_str))
        .or_else(|| why.downcast_ref::<&str>().copied())
        .unwrap_or("a panic without a message")
}

/// A server on `<dir>/<name>.*`; a follower when it is given a primary.
pub(super) fn serve(dir: &Path, name: &str, primary: Option<&str>) -> (ChildGuard, ServerAddrs) {
    let mut b = ServerBuilder::new()
        .arg_path(&dir.join(format!("{name}.db")))
        .arg("-")
        .arg_path(&dir.join(format!("{name}.wal")))
        .with_pgwire()
        .with_mysqlwire()
        .with_repl();
    if let Some(primary) = primary {
        b = b.env("SPG_FOLLOW_OF", primary);
    }
    let (child, addrs) = b.spawn();
    (ChildGuard(child), addrs)
}

/// What differs from PostgreSQL: answers, then rows in each of four places.
fn play(scene: &Scene, extended: bool) -> Vec<String> {
    let dir = unique_dir();
    let (primary, addrs) = serve(&dir, "p", None);
    let follower = (scene.followed).then(|| serve(&dir, "f", addrs.repl.as_deref()));
    let mut told = answers(scene, &addrs, extended);
    told.extend(read("online", &addrs, &scene.reads));
    if let Some((_follower, f_addrs)) = follower {
        told.extend(caught_up(&dir));
        told.extend(read("follower", &f_addrs, &scene.reads));
    }
    told.extend(after_stops(&dir, "p", primary, &scene.reads));
    told
}

/// Two starts, each after a forced stop, on the files of `name`.
pub(super) fn after_stops(
    dir: &Path,
    name: &str,
    mut server: ChildGuard,
    reads: &[(&str, &str)],
) -> Vec<String> {
    let mut told = Vec::new();
    for place in ["start 1", "start 2"] {
        drop(server);
        let started = serve(dir, name, None);
        server = started.0;
        let addrs = started.1;
        told.extend(read(place, &addrs, reads));
        let set_aside = [("SELECT count(*) FROM spg_wal_quarantine", "(0)")];
        told.extend(read(place, &addrs, &set_aside));
    }
    told
}

pub(super) fn read(place: &str, addrs: &ServerAddrs, reads: &[(&str, &str)]) -> Vec<String> {
    let mut s = Session::postgres(addrs.pgwire.as_deref().unwrap());
    (reads.iter())
        .filter_map(|(sql, want)| {
            let got = s.rows(sql);
            (got != *want).then(|| format!("{place}: {sql}: {got}, PostgreSQL {want}"))
        })
        .collect()
}

/// The follower has applied the primary's log to its end.
fn caught_up(dir: &Path) -> Option<String> {
    let until = Instant::now() + Duration::from_secs(15);
    loop {
        let written = common::wal_log_bytes(&dir.join("p.wal")).len() as u64;
        let applied = (std::fs::read(dir.join("f.wal.applied_pos")).ok())
            .and_then(|b| b.try_into().ok())
            .map_or(0, u64::from_le_bytes);
        if written > 0 && applied >= written {
            return None;
        }
        if Instant::now() > until {
            return Some("the follower did not apply the log to its end".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Run the steps and tell every answer that is not PostgreSQL's.
fn answers(scene: &Scene, addrs: &ServerAddrs, extended: bool) -> Vec<String> {
    let pg = addrs.pgwire.as_deref().unwrap();
    let mut setup = Session::postgres(pg);
    for sql in &scene.setup {
        let said = setup.ask(sql, false).expect(sql);
        assert!(!said.contains("ERROR"), "{sql}: {said}");
    }
    drop(setup);
    let mut sessions: BTreeMap<&str, Session> = BTreeMap::new();
    let (mut snapshot, mut got) = (String::new(), Vec::new());
    for step in &scene.steps {
        let (name, how) = step.who.split_at(1);
        let s = sessions.entry(name).or_insert_with(|| match name {
            "M" => Session::mysql(addrs.mysqlwire.as_deref().unwrap()),
            "N" => Session::native(&addrs.native),
            _ => Session::postgres(pg),
        });
        got.push(match step.sql.split_once(" <- ") {
            Some((sql, line)) => s.copy(sql, line),
            None => {
                if !step.sql.is_empty() {
                    let sql = step.sql.replace("@E", &snapshot);
                    s.send(&sql, how == "x" || extended && how != "s");
                }
                let within = if step.want == "WAITS" {
                    WATCHED
                } else {
                    Duration::from_secs(10)
                };
                s.answer(within).unwrap_or_else(|| "WAITS".into())
            }
        });
        if step.want == "@E" {
            let said = got.last_mut().unwrap();
            snapshot = said[1..said.find(')').expect("a snapshot")].into();
            *said = "@E".into();
        }
    }
    let mut want: Vec<String> = scene.steps.iter().map(wanted).collect();
    if scene.late_refusal {
        refused_at_commit(scene, &got, &mut want);
    }
    (scene.steps.iter().zip(got.iter().zip(&want)))
        .filter(|(_, (got, want))| got != want)
        .map(|(s, (got, want))| format!("{} {}: {got}, PostgreSQL {want}", s.who, s.sql))
        .collect()
}

/// PostgreSQL's answer to the step, for M and N as their protocols say it.
fn wanted(step: &Step) -> String {
    if step.who != "M" && step.who != "N" {
        return step.want.into();
    }
    if step.who == "N" && step.want.contains("ERROR ") {
        return "ERROR".into();
    }
    if step.want.starts_with('(') {
        return step.want.rsplit_once(" SELECT ").unwrap().0.into();
    }
    let changed = ["INSERT", "UPDATE", "DELETE"];
    let count = (step.want.rsplit_once(' '))
        .filter(|_| changed.iter().any(|tag| step.want.starts_with(tag)))
        .map_or("0", |(_, n)| n);
    format!("OK {count}")
}

/// Where PostgreSQL refuses A's statement with 40001, A's COMMIT may.
fn refused_at_commit(scene: &Scene, got: &[String], want: &mut [String]) {
    let refused = (want.iter())
        .position(|w| w.starts_with("ERROR 40001"))
        .expect("a refusal");
    let commit = (scene.steps.iter())
        .rposition(|s| s.who == "A" && s.sql == "COMMIT")
        .expect("A's COMMIT");
    if !got[refused].contains("ERROR") && got[commit].starts_with("ERROR 40001 ") {
        want[refused].clone_from(&got[refused]);
        want[commit].clone_from(&got[commit]);
    }
}
