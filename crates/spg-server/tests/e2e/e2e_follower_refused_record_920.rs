//! A record of the primary's that a follower cannot apply stops the
//! replication there, at every start, and the follower says what to do. It
//! was passed over at the next start, and the two differed from then on.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::common::{ChildGuard, wait_until, wal_log_bytes};
use crate::e2e_follower_position_920::{
    EXIT_AT, Follower, Primary, alone, copied, exit_code, move_away, stop,
};
use crate::e2e_table_locks_920::{connect, q, unique_dir};

/// A follower whose error output is kept beside its files.
pub(crate) struct Heard {
    pub(crate) child: ChildGuard,
    said: PathBuf,
}

impl Heard {
    pub(crate) fn start(dir: &Path, of: &str, env: &[(&str, &str)]) -> Self {
        let said = dir.join("said");
        let child = Command::new(env!("CARGO_BIN_EXE_spg-server"))
            .arg("127.0.0.1:0")
            .arg(dir.join("d.spgdb"))
            .arg("-")
            .arg(dir.join("d.wal"))
            .env("SPG_PG_ADDR", "127.0.0.1:0")
            .env("SPG_FOLLOW_OF", of)
            .envs(env.iter().copied())
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&said).unwrap())
            .spawn()
            .map(ChildGuard)
            .unwrap();
        Self { child, said }
    }

    /// The whole lines so far: the server writes one in pieces.
    pub(crate) fn read(&self) -> String {
        let mut said = std::fs::read_to_string(&self.said).unwrap();
        said.truncate(said.rfind('\n').map_or(0, |end| end + 1));
        said
    }

    /// The stream was refused at least twice in this process: what it said
    /// the last time.
    pub(crate) fn refused(&self) -> String {
        let mark = "follower error: the primary's record at position ";
        let twice = wait_until(Duration::from_secs(20), || {
            self.read().matches(mark).count() >= 2
        });
        let all = self.read();
        assert!(twice, "{all}");
        let last = &all[all.rfind(mark).unwrap() + mark.len()..];
        last[..last.find('\n').unwrap_or(last.len())].to_owned()
    }

    pub(crate) fn follower(self, dir: &Path) -> Follower {
        let pg = self.pg();
        Follower {
            child: self.child,
            dir: dir.to_path_buf(),
            s: connect(&pg),
            pg,
        }
    }

    pub(crate) fn pg(&self) -> String {
        let mark = "pg-wire listening on ";
        let there = wait_until(Duration::from_secs(20), || self.read().contains(mark));
        let all = self.read();
        assert!(there, "{all}");
        let rest = &all[all.find(mark).unwrap() + mark.len()..];
        rest[..rest.find([' ', '\n']).unwrap()].to_owned()
    }
}

/// The files of a follower that has run `sql` as a primary of its own.
pub(crate) fn written_alone(p: &mut Primary, sql: &str) -> PathBuf {
    let mut f = p.follower(&unique_dir(), &[]);
    copied(&mut f);
    let dir = stop(f);
    alone(&dir, sql);
    dir
}

/// A follower that has written `sql` as a primary of its own, killed with
/// what `then` made the primary log in its own log and not applied.
pub(crate) fn stopped_at(p: &mut Primary, sql: &str, then: &[&str]) -> PathBuf {
    let dir = written_alone(p, sql);
    for sql in then {
        p.run(sql);
    }
    let mut f = Heard::start(&dir, &p.repl, &[(EXIT_AT, "logged:1")]);
    assert_eq!(exit_code(&mut f.child), Some(86), "{}", f.read());
    dir
}

/// Three starts, each refused at the same record, with the same rows and
/// the same log; what each of them said.
fn stays_there(p: &Primary, dir: &Path, rows: &str, want: &str) -> Vec<String> {
    let mut seen = Vec::new();
    for _ in 0..3 {
        let mut f = Heard::start(dir, &p.repl, &[]);
        let said = f.refused();
        let mut s = connect(&f.pg());
        assert_eq!(q(&mut s, rows).map(|r| r.concat()), Ok(want.into()));
        let end = end_at_rest(dir);
        assert_eq!(q(&mut s, rows).map(|r| r.concat()), Ok(want.into()));
        let none = q(&mut s, "SELECT count(*) FROM spg_wal_quarantine");
        assert_eq!(none, Ok(vec!["0".into()]));
        let _ = f.child.0.kill();
        let _ = f.child.0.wait();
        seen.push((end, said));
    }
    let place = |(end, said): &(usize, String)| {
        let position = said.split(' ').next().unwrap();
        (*end, position.parse::<u64>().unwrap())
    };
    assert!(
        seen.iter().all(|s| place(s) == place(&seen[0])),
        "{seen:#?}"
    );
    seen.into_iter().map(|(_, said)| said).collect()
}

/// Where the log ends while the follower is refused again and again: no
/// retry logs the record.
fn end_at_rest(dir: &Path) -> usize {
    let ends: Vec<usize> = std::iter::repeat_with(|| {
        std::thread::sleep(Duration::from_millis(20));
        wal_log_bytes(&dir.join("d.wal")).len()
    })
    .take(60)
    .collect();
    assert!(ends.iter().all(|e| *e == ends[0]), "it moves: {ends:?}");
    ends[0]
}

/// The files moved away, as the message says, and a start with nothing.
fn copied_anew(p: &mut Primary, dir: &Path) {
    move_away(dir);
    let mut f = p.follower(dir, &[]);
    p.followed_by(&mut f, "a new copy");
}

pub(crate) const X: &str = "SELECT count(*) FROM x";
pub(crate) const BOTH_WAYS: &str = "remove the object the record collides with";
pub(crate) const NEW_COPY: &str = "make a new base copy";

#[test]
fn a_statement_a_follower_cannot_apply_stops_it_at_every_start() {
    let mut p = Primary::new();
    let then = [
        "CREATE TABLE x (i int)",
        "INSERT INTO x VALUES (1)",
        "INSERT INTO nk VALUES (2)",
    ];
    let dir = stopped_at(&mut p, "CREATE TABLE x (i int)", &then);
    let rows = "SELECT (SELECT count(*) FROM nk) || ' ' || (SELECT count(*) FROM x)";
    let said = stays_there(&p, &dir, rows, "1 0");
    for part in ["CREATE TABLE x (i int)", BOTH_WAYS, NEW_COPY] {
        assert!(said.iter().all(|s| s.contains(part)), "{said:#?}");
    }

    let other = unique_dir();
    for e in std::fs::read_dir(&dir).unwrap().flatten() {
        std::fs::copy(e.path(), other.join(e.file_name())).unwrap();
    }
    alone(&dir, "DROP TABLE x");
    let mut f = p.follower(&dir, &[]);
    p.followed_by(&mut f, "the object removed");
    assert_eq!(q(&mut f.s, X), q(&mut p.s, X));
    let mut f = p.follower(&stop(f), &[]);
    p.followed_by(&mut f, "the object removed, and a restart");
    assert_eq!(q(&mut f.s, X), q(&mut p.s, X));

    copied_anew(&mut p, &other);
}

#[test]
fn a_transaction_a_follower_cannot_apply_stops_it_whole() {
    let mut p = Primary::new();
    p.run("CREATE TABLE x (i int, j int)");
    let then = [
        "BEGIN; INSERT INTO nk VALUES (2); INSERT INTO x VALUES (1, 1); COMMIT",
        "INSERT INTO nk VALUES (3)",
    ];
    let dir = stopped_at(&mut p, "DROP TABLE x; CREATE TABLE x (i int)", &then);
    let rows = "SELECT (SELECT string_agg(id::text, ',') FROM nk) || ' ' || \
                (SELECT count(*) FROM x)";
    let said = stays_there(&p, &dir, rows, "1 0");
    let new_copy_only = |s: &String| s.contains(NEW_COPY) && !s.contains(BOTH_WAYS);
    assert!(said.iter().all(new_copy_only), "{said:#?}");
    copied_anew(&mut p, &dir);
}
