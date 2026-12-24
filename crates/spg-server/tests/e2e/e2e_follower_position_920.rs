//! A follower's log and its place in the primary's log move together: after
//! a stop, a failure or a checkpoint at any point it has what the primary
//! has, once, and its log is still the primary's, byte for byte.

use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::common::{ChildGuard, ServerBuilder, wait_until, wal_log_bytes};
use crate::e2e_drop_column_920::one;
use crate::e2e_follower_refused_record_920::Heard;
use crate::e2e_follower_sessions_920::{SESSION, records};
use crate::e2e_scram_client::scram_login;
use crate::e2e_table_locks_920::{connect, q, unique_dir};

pub(crate) const EXIT_AT: &str = "SPG_CHAOS_FOLLOWER_EXIT_AT";
pub(crate) const FAIL_AT: &str = "SPG_CHAOS_FOLLOWER_FAIL_AT";
pub(crate) const HOLD_AT: &str = "SPG_CHAOS_FOLLOWER_HOLD_AT";

/// Every table's rows, and the marker's.
const STATE: &str = "SELECT \
    (SELECT string_agg(id || ':' || n, ',' ORDER BY id, n) FROM pk) || ' nk ' || \
    (SELECT string_agg(id::text, ',' ORDER BY id) FROM nk) || ' uk ' || \
    (SELECT string_agg(id || ':' || n, ',' ORDER BY id, n) FROM uk) || ' m ' || \
    (SELECT string_agg(k::text, ',' ORDER BY k) FROM m)";

pub(crate) fn server(dir: &Path, env: &[(&str, &str)]) -> ServerBuilder {
    let mut b = ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .with_repl();
    for (k, v) in env {
        b = b.env(*k, *v);
    }
    b
}

/// The exit code of a process that ends by itself.
pub(crate) fn exit_code(child: &mut ChildGuard) -> Option<i32> {
    let mut code = None;
    wait_until(Duration::from_secs(20), || {
        code = child.0.try_wait().unwrap();
        code.is_some()
    });
    code.and_then(|c| c.code())
}

pub(crate) struct Primary {
    _child: ChildGuard,
    pub(crate) dir: PathBuf,
    pub(crate) s: TcpStream,
    pub(crate) pg: String,
    pub(crate) repl: String,
    marker: i32,
}

pub(crate) struct Follower {
    pub(crate) child: ChildGuard,
    pub(crate) dir: PathBuf,
    pub(crate) s: TcpStream,
    pub(crate) pg: String,
}

impl Primary {
    pub(crate) fn new() -> Self {
        let dir = unique_dir();
        let (child, addrs) = server(&dir, &[]).spawn();
        let mut s = connect(addrs.pgwire.as_ref().unwrap());
        for sql in [
            "CREATE TABLE pk (id int PRIMARY KEY, n int)",
            "CREATE TABLE nk (id int)",
            "CREATE TABLE uk (id int, n int)",
            "CREATE TABLE m (k int)",
            "INSERT INTO pk VALUES (1, 1), (2, 2)",
            "INSERT INTO nk VALUES (1)",
            "INSERT INTO uk VALUES (1, 1)",
            "INSERT INTO m VALUES (0)",
        ] {
            q(&mut s, sql).unwrap();
        }
        Self {
            _child: ChildGuard(child),
            dir,
            s,
            pg: addrs.pgwire.unwrap(),
            repl: addrs.repl.unwrap(),
            marker: 0,
        }
    }

    pub(crate) fn run(&mut self, sql: &str) {
        q(&mut self.s, sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    }

    /// A follower in `dir` that has what is there now.
    pub(crate) fn follower(&mut self, dir: &Path, env: &[(&str, &str)]) -> Follower {
        let mut all = vec![("SPG_FOLLOW_OF", self.repl.as_str())];
        all.extend_from_slice(env);
        let (child, addrs) = server(dir, &all).spawn();
        let pg = addrs.pgwire.unwrap();
        Follower {
            child: ChildGuard(child),
            dir: dir.to_path_buf(),
            s: connect(&pg),
            pg,
        }
    }

    /// The follower answers as the primary does, a row written now included.
    pub(crate) fn followed_by(&mut self, f: &mut Follower, case: &str) {
        self.marker += 1;
        self.run(&format!("INSERT INTO m VALUES ({})", self.marker));
        self.same(f, case);
    }

    /// The follower comes to answer as the primary does, and its log is
    /// the primary's.
    pub(crate) fn same(&mut self, f: &mut Follower, case: &str) {
        let want = one(&mut self.s, STATE);
        let mut got = Ok(Vec::new());
        let end = format!(" m {}", want.rsplit_once(" m ").unwrap().1);
        wait_until(Duration::from_secs(20), || {
            got = q(&mut f.s, STATE);
            got.as_ref().is_ok_and(|r| r.concat().ends_with(&end))
        });
        assert_eq!(got, Ok(vec![want]), "{case}");
        let copied = wait_until(Duration::from_secs(5), || self.is_copied_by(&f.dir));
        assert!(copied, "{case}: the follower's log is not the primary's");
    }

    /// Whether the log in `dir` is, from where its pair says on, this one's
    /// to its end. Only for logs that start at LSN 0.
    fn is_copied_by(&self, dir: &Path) -> bool {
        let Some((p0, l0)) = pair_of(dir) else {
            return false;
        };
        let (ours, theirs) = (self.log(), wal_log_bytes(&dir.join("d.wal")));
        theirs.get(l0..).is_some_and(|t| ours.get(p0..) == Some(t))
    }

    fn log(&self) -> Vec<u8> {
        wal_log_bytes(&self.dir.join("d.wal"))
    }
}

/// `<wal>.follow_base`: the primary's position and the LSN here it is at.
fn pair_of(dir: &Path) -> Option<(usize, usize)> {
    let bytes = std::fs::read(dir.join("d.wal.follow_base")).ok()?;
    let at = |i: usize| u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap()) as usize;
    Some((at(0), at(8)))
}

pub(crate) fn stop(mut f: Follower) -> PathBuf {
    let _ = f.child.0.kill();
    let _ = f.child.0.wait();
    f.dir
}

/// `sql` arrives at a follower that ends at `place`; it starts again, and
/// once more.
fn stopped_and_started_again(place: &str, sql: &str) {
    let case = format!("{sql} at {place}");
    let mut p = Primary::new();
    let mut f = p.follower(&unique_dir(), &[(EXIT_AT, place)]);
    copied(&mut f);
    p.run(sql);
    assert_eq!(exit_code(&mut f.child), Some(86), "{case}");
    let mut f = p.follower(&f.dir, &[]);
    p.followed_by(&mut f, &case);
    let mut f = p.follower(&stop(f), &[]);
    p.followed_by(&mut f, &case);
}

/// The first copy is there, its position too (0 until then): what comes
/// next comes as frames.
pub(crate) fn copied(f: &mut Follower) {
    let there = wait_until(Duration::from_secs(20), || {
        q(&mut f.s, "SELECT count(*) FROM m").is_ok_and(|r| r == ["1"])
            && std::fs::read(f.dir.join("d.wal.applied_pos")).is_ok_and(|p| p != [0; 8])
    });
    assert!(there, "no copy");
}

const TRANSACTION: &str = "BEGIN; INSERT INTO nk VALUES (2); UPDATE uk SET n = n + 1; \
     INSERT INTO pk VALUES (3, 3); COMMIT";

#[test]
fn a_write_in_front_of_a_stop_takes_effect_once() {
    for sql in [
        "INSERT INTO nk VALUES (2)",
        "UPDATE uk SET n = n + 1",
        "DELETE FROM pk WHERE id = 2",
        "UPDATE pk SET id = id + 10",
        TRANSACTION,
        "ALTER TABLE nk ADD COLUMN extra int DEFAULT 5",
    ] {
        stopped_and_started_again("applied:1", sql);
    }
}

#[test]
fn a_stop_in_front_of_or_inside_the_apply_is_no_other_case() {
    for place in ["synced:1", "logged:1", "record:1", "record:2", "record:4"] {
        stopped_and_started_again(place, "INSERT INTO nk VALUES (2)");
    }
}

/// Between the stop and the next follow the server is a primary of its own,
/// which writes to the log.
#[test]
fn a_start_alone_in_between_loses_and_doubles_nothing() {
    let mut p = Primary::new();
    let mut f = p.follower(&unique_dir(), &[(EXIT_AT, "applied:1")]);
    copied(&mut f);
    p.run("INSERT INTO nk VALUES (2)");
    assert_eq!(exit_code(&mut f.child), Some(86));
    {
        let env = [("SPG_ADMIN_PASSWORD", "pw")];
        let (child, addrs) = server(&f.dir, &env).spawn();
        let _child = ChildGuard(child);
        let mut s = scram_login(addrs.pgwire.as_ref().unwrap(), "admin", "pw");
        q(&mut s, "CREATE TABLE mine (id int)").unwrap();
        q(&mut s, "INSERT INTO mine VALUES (1)").unwrap();
        assert_eq!(pair_of(&f.dir), None);
    }
    let env = [("SPG_FOLLOW_OF", p.repl.as_str())];
    let (child, addrs) = server(&f.dir, &env).spawn();
    let s = scram_login(addrs.pgwire.as_ref().unwrap(), "admin", "pw");
    let mut f = Follower {
        child: ChildGuard(child),
        dir: f.dir,
        s,
        pg: addrs.pgwire.unwrap(),
    };
    p.followed_by(&mut f, "after a start alone");
    assert_eq!(one(&mut f.s, "SELECT count(*) FROM mine"), "1");
}

/// A follower that commits asynchronously writes no durability marker: the
/// log stays the primary's, and one pair does for all of it.
#[test]
fn an_asynchronous_follower_keeps_its_pair() {
    let env = [("SPG_SYNCHRONOUS_COMMIT", "off")];
    let mut p = Primary::new();
    let mut f = p.follower(&unique_dir(), &env);
    copied(&mut f);
    let mut pairs = Vec::new();
    for _ in 0..2 {
        p.followed_by(&mut f, "live");
        std::thread::sleep(Duration::from_millis(300));
        pairs.push(pair_of(&f.dir));
    }
    assert!(pairs[0].is_some() && pairs[0] == pairs[1], "{pairs:?}");
    let mut f = p.follower(&stop(f), &env);
    p.followed_by(&mut f, "after a restart");
    assert_eq!(pair_of(&f.dir), pairs[0]);
}

/// An error at any point of a frame leaves the log at what is applied, so
/// the same process goes on from there and a restart finds nothing twice.
#[test]
fn a_frame_that_fails_is_taken_out_of_the_log_again() {
    for place in ["synced:1", "logged:1", "record:2", "record:4", "applied:1"] {
        let mut p = Primary::new();
        let mut f = p.follower(&unique_dir(), &[(FAIL_AT, place)]);
        copied(&mut f);
        let before = p.log().len();
        p.run(TRANSACTION);
        // `record:2` fails behind the record that says whose the next one is
        assert_eq!(records(&p.log()[before..])[1].0, SESSION);
        p.followed_by(&mut f, &format!("live, {place}"));
        let mut f = p.follower(&stop(f), &[]);
        p.followed_by(&mut f, &format!("after a restart, {place}"));
    }
}

/// A later copy cut short leaves no pair for the log it put away.
#[test]
fn a_later_copy_cut_short_is_made_again() {
    let mut p = Primary::new();
    let mut f = p.follower(&unique_dir(), &[]);
    copied(&mut f);
    p.followed_by(&mut f, "live");
    let dir = stop(f);
    assert!(pair_of(&dir).is_some());
    // the checkpoint takes away the record the follower would ask for
    p.run("INSERT INTO nk VALUES (2)");
    p.run("CHECKPOINT");
    let mut f = Heard::start(&dir, &p.repl, &[(EXIT_AT, "installed:1")]);
    assert_eq!(exit_code(&mut f.child), Some(86), "{}", f.read());
    assert_eq!(pair_of(&dir), None);
    let mut f = p.follower(&dir, &[]);
    p.marker += 1;
    let marker = p.marker;
    p.run(&format!("INSERT INTO m VALUES ({marker})"));
    let want = one(&mut p.s, STATE);
    let same = wait_until(Duration::from_secs(20), || {
        q(&mut f.s, STATE).is_ok_and(|r| r.concat() == want)
    });
    assert!(same, "{want} is not {:?}", q(&mut f.s, STATE));
}

/// The database file is replaced whole: a stop while the copy is written
/// leaves the old one, never a part of the new one.
#[test]
fn a_copy_never_stands_half_written() {
    let mut p = Primary::new();
    let mut f = p.follower(&unique_dir(), &[]);
    copied(&mut f);
    let dir = stop(f);
    let db = dir.join("d.spgdb");
    let before = std::fs::read(&db).unwrap();
    let mut old = std::fs::File::open(&db).unwrap();
    p.run("INSERT INTO nk VALUES (2)");
    p.run("CHECKPOINT");
    let mut f = Heard::start(&dir, &p.repl, &[(EXIT_AT, "snapshot:1")]);
    assert_eq!(exit_code(&mut f.child), Some(86), "{}", f.read());
    assert_ne!(std::fs::read(&db).unwrap(), before, "no copy was made");
    let mut kept = Vec::new();
    std::io::Read::read_to_end(&mut old, &mut kept).unwrap();
    assert!(kept == before, "the old file was written over");
}

/// Its database file and its log are moved away and nothing else: what is
/// left beside them says nothing about the new copy.
#[test]
fn a_new_copy_does_not_take_up_the_old_position() {
    let mut p = Primary::new();
    let mut f = p.follower(&unique_dir(), &[]);
    copied(&mut f);
    p.followed_by(&mut f, "live");
    let dir = stop(f);
    p.run("INSERT INTO nk VALUES (2)");
    p.run("UPDATE uk SET n = n + 1");
    let old_pair = pair_of(&dir).unwrap();
    let position = || std::fs::read(dir.join("d.wal.applied_pos")).unwrap();
    let old = position();
    move_away(&dir);
    let f = p.follower(&dir, &[]);
    let there = wait_until(
        Duration::from_secs(20),
        || !matches!(position(), now if now == old || now == [0; 8]),
    );
    assert!(there, "no copy");
    let pair = pair_of(&stop(f)).unwrap();
    assert!(pair.0 > old_pair.0, "{pair:?} is the old {old_pair:?}");
    let mut f = p.follower(&dir, &[]);
    p.followed_by(&mut f, "after a restart");
}

/// Start the server in `dir` without a primary and run `sql` there.
pub(crate) fn alone(dir: &Path, sql: &str) {
    let (child, addrs) = server(dir, &[]).spawn();
    let _child = ChildGuard(child);
    q(&mut connect(addrs.pgwire.as_ref().unwrap()), sql).unwrap();
}

/// What the message to an operator says to move away for a new copy.
pub(crate) fn move_away(dir: &Path) {
    let away = dir.join("away");
    std::fs::create_dir(&away).unwrap();
    for name in ["d.spgdb", "d.wal"] {
        std::fs::rename(dir.join(name), away.join(name)).unwrap();
    }
}

/// Text the log cannot make short: a statement longer than one frame.
pub(crate) fn noise(len: usize) -> String {
    let mut x = 0x2545_F491_4F6C_DD1D_u64;
    std::iter::repeat_with(|| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        char::from(b'!' + u8::try_from(x % 90).unwrap())
    })
    .filter(|c| *c != '\'' && *c != '\\')
    .take(len)
    .collect()
}

/// Wait until the follower is held, and for the function to let it go.
pub(crate) fn held(file: &Path) -> impl FnOnce() + use<> {
    let (file, reached) = (
        file.to_path_buf(),
        PathBuf::from(format!("{}.reached", file.display())),
    );
    let there = wait_until(Duration::from_secs(20), || reached.exists());
    assert!(there, "never held");
    move || std::fs::remove_file(file).unwrap()
}

/// The file whose removal ends a hold.
pub(crate) fn hold_file(dir: &Path) -> PathBuf {
    let file = dir.join("hold");
    std::fs::write(&file, b"").unwrap();
    file
}

/// A follower's checkpoint between the two frames of one statement: the new
/// log begins with the whole statement, not with its second half.
#[test]
fn a_checkpoint_between_two_frames_of_a_statement_loses_neither() {
    for fails in [false, true] {
        let mut p = Primary::new();
        let dir = unique_dir();
        let hold = hold_file(&dir);
        let at = format!("frame:2:{}", hold.display());
        let mut env = vec![(HOLD_AT, at.as_str())];
        if fails {
            env.push((FAIL_AT, "logged:1"));
        }
        let mut f = p.follower(&dir, &env);
        copied(&mut f);
        p.run(&format!(
            "CREATE TABLE big (a int, s text DEFAULT '{}')",
            noise(6000)
        ));
        let go_on = held(&hold);
        q(&mut f.s, "CHECKPOINT").unwrap();
        let headed = |dir: &Path| {
            let log = wal_log_bytes(&dir.join("d.wal"));
            // ORIGIN, then VERSION
            (log.get(8) == Some(&0x0A), log.get(17 + 8) == Some(&0x11))
        };
        assert_eq!(headed(&dir), (true, true));
        go_on();
        let case = format!("fails {fails}");
        checkpointed_then_same(&mut p, &mut f, &case);
        assert_eq!(headed(&dir), (true, true), "{case}");
        let mut f = p.follower(&stop(f), &[]);
        checkpointed_then_same(&mut p, &mut f, &case);
    }
}

/// [`Primary::followed_by`] for a follower with a checkpoint of its own.
pub(crate) fn checkpointed_then_same(p: &mut Primary, f: &mut Follower, case: &str) {
    p.marker += 1;
    let marker = p.marker;
    p.run(&format!("INSERT INTO m VALUES ({marker})"));
    let big = "SELECT count(*) FROM pg_class WHERE relname = 'big'";
    let want = (one(&mut p.s, STATE), one(&mut p.s, big));
    let mut got = (Ok(Vec::new()), Ok(Vec::new()));
    let same = wait_until(Duration::from_secs(20), || {
        got = (q(&mut f.s, STATE), q(&mut f.s, big));
        got == (Ok(vec![want.0.clone()]), Ok(vec![want.1.clone()]))
    });
    assert!(same, "{case}: {want:?} is not {got:?}");
}

/// A checkpoint waits for a frame that is in the log and not applied: its
/// snapshot would not have it, and its new log neither.
#[test]
fn a_checkpoint_does_not_part_the_log_from_the_engine() {
    let mut p = Primary::new();
    let dir = unique_dir();
    let hold = hold_file(&dir);
    let at = format!("logged:1:{}", hold.display());
    let mut f = p.follower(&dir, &[(HOLD_AT, at.as_str()), (EXIT_AT, "applied:1")]);
    copied(&mut f);
    p.run("INSERT INTO nk VALUES (2)");
    let go_on = held(&hold);
    let mut other = connect(&f.pg);
    let (answered, answer) = std::sync::mpsc::channel();
    let checkpoint = std::thread::spawn(move || {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = q(&mut other, "CHECKPOINT");
            let _ = answered.send(());
        }));
    });
    let _ = answer.recv_timeout(Duration::from_secs(2));
    go_on();
    assert_eq!(exit_code(&mut f.child), Some(86));
    checkpoint.join().unwrap();
    let mut f = p.follower(&dir, &[]);
    checkpointed_then_same(&mut p, &mut f, "after a restart");
}
