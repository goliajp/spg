//! `CREATE INDEX IF NOT EXISTS` over a key the table has is skipped and logged
//! as any statement that ran, on the MySQL port. The log is replayed over the
//! keys each statement met, so a start and a follower end with the same keys,
//! in the same order, and the same rows, and set nothing aside.

use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::Barrier;
use std::time::Duration;

use crate::common::{ChildGuard, ServerAddrs, ServerBuilder, wait_until};
use crate::e2e_mysql_index_if_not_exists_920::{execute_prepared, read_answer};
use crate::e2e_mysql_nonstrict_update_null_920::{crash, rows};
use crate::e2e_mysqlwire_query::{auth_open_mode, exec_ok, send_query};
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

pub(crate) fn started(dir: &Path, follows: Option<&str>) -> (ChildGuard, ServerAddrs) {
    let mut b = ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .with_mysqlwire()
        .with_repl();
    if let Some(primary) = follows {
        b = b.env("SPG_FOLLOW_OF", primary);
    }
    let (child, addrs) = b.spawn();
    (ChildGuard(child), addrs)
}

pub(crate) fn mysql(addrs: &ServerAddrs) -> TcpStream {
    auth_open_mode(addrs.mysqlwire.as_ref().unwrap())
}

fn postgres(addrs: &ServerAddrs) -> TcpStream {
    connect(addrs.pgwire.as_ref().unwrap())
}

fn all(s: &mut TcpStream, sqls: &[&str]) {
    for sql in sqls {
        assert!(answer(s, sql).is_ok(), "{sql}");
    }
}

/// The statement's warning count, or its errno.
pub(crate) fn answer(s: &mut TcpStream, sql: &str) -> Result<u16, u16> {
    send_query(s, sql);
    read_answer(s)
}

/// SHOW INDEX in its order, as `name(column)`, `!` behind a unique key's.
fn keys(s: &mut TcpStream, table: &str) -> String {
    let shown: Vec<String> = (rows(s, &format!("SHOW INDEX FROM {table}")).iter())
        .map(|r| {
            let cells: Vec<_> = r.split('|').collect();
            let unique = if cells[1] == "0" { "!" } else { "" };
            format!("{}{unique}({})", cells[2], cells[4])
        })
        .collect();
    shown.join(" ")
}

/// Every table's keys and rows, as a new session finds them.
fn state(addrs: &ServerAddrs, tables: &[&str]) -> Vec<String> {
    let mut s = mysql(addrs);
    (tables.iter())
        .map(|t| {
            let kept = rows(&mut s, &format!("SELECT * FROM {t} ORDER BY 1")).join(" ");
            format!("{t}: {}: {kept}", keys(&mut s, t))
        })
        .collect()
}

fn set_aside(addrs: &ServerAddrs) -> Vec<String> {
    let sql = "SELECT count(*) FROM spg_wal_quarantine";
    ok(&mut postgres(addrs), sql)
}

/// Kills the server and starts it again on `dir`, twice.
pub(crate) fn comes_back(
    dir: &Path,
    server: (ChildGuard, ServerAddrs),
    tables: &[&str],
    want: &[&str],
) {
    let (mut guard, mut addrs) = server;
    for start in 0..3 {
        assert_eq!(state(&addrs, tables), want, "start {start}");
        assert_eq!(set_aside(&addrs), ["0"], "start {start}");
        crash(guard);
        (guard, addrs) = started(dir, None);
    }
}

fn dir() -> PathBuf {
    let dir = unique_dir();
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn logged(dir: &Path, sql: &str) -> bool {
    let log = std::fs::read(dir.join("d.wal")).unwrap();
    log.windows(sql.len()).any(|w| w == sql.as_bytes())
}

/// Waits until `follower` has the primary's `tables`.
fn catches_up(follower: &ServerAddrs, tables: &[&str], want: &[String]) {
    let mut s = postgres(follower);
    let there = tables.iter().map(|t| format!("'{t}'")).collect::<Vec<_>>();
    let made = format!(
        "SELECT count(*) FROM pg_tables WHERE tablename IN ({})",
        there.join(", ")
    );
    let count = tables.len().to_string();
    let mut got = Vec::new();
    let same = wait_until(Duration::from_secs(60), || {
        if ok(&mut s, &made) == [count.clone()] {
            got = state(follower, tables);
        }
        got == want
    });
    assert!(same, "{got:?}");
    assert_eq!(set_aside(follower), ["0"]);
}

#[test]
fn a_skipped_statement_is_skipped_again_at_a_start() {
    let dir = dir();
    let server = started(&dir, None);
    let mut s = mysql(&server.1);
    exec_ok(
        &mut s,
        "CREATE TABLE t (id INT PRIMARY KEY, a INT, b INT, KEY k (a))",
    );
    let skipped = "CREATE INDEX IF NOT EXISTS `K` ON t (b)";
    assert_eq!(answer(&mut s, skipped), Ok(1));
    let prepared = "CREATE UNIQUE INDEX IF NOT EXISTS `K` ON t (b)";
    assert_eq!(execute_prepared(&mut s, prepared), Ok(1));
    exec_ok(&mut s, "INSERT INTO t VALUES (1, 7, 7), (2, 7, 7)");
    assert!(logged(&dir, skipped) && logged(&dir, prepared));
    let want = ["t: PRIMARY!(id) k(a): 1|7|7 2|7|7"];
    comes_back(&dir, server, &["t"], &want);
}

const IN_ROUTINES: &[&str] = &["t", "t2", "t3", "t5", "t6", "t8", "t9"];

const BLOCK: &str = "DO $$ BEGIN \
     CREATE INDEX IF NOT EXISTS k ON t9 (a); INSERT INTO t9 VALUES (1, 1); END $$";

/// Routines whose body skips `k` and inserts a row; `t8` has no key a row is
/// logged by.
fn make_routines(p: &mut TcpStream) {
    for t in IN_ROUTINES {
        let id = if *t == "t8" {
            "id int"
        } else {
            "id int PRIMARY KEY"
        };
        ok(p, &format!("CREATE TABLE {t} ({id}, a int)"));
        ok(p, &format!("CREATE INDEX k ON {t} (a)"));
    }
    for (name, t) in [("p", "t"), ("p2", "t2"), ("p8", "t8")] {
        ok(
            p,
            &format!(
                "CREATE PROCEDURE {name}() LANGUAGE sql AS $$ \
                 CREATE INDEX IF NOT EXISTS k ON {t} (a); INSERT INTO {t} VALUES (1, 1) $$"
            ),
        );
    }
    for sql in [
        "CREATE PROCEDURE pl() LANGUAGE plpgsql AS $$ BEGIN \
         CREATE INDEX IF NOT EXISTS k ON t3 (a); INSERT INTO t3 VALUES (1, 1); END $$",
        "CREATE FUNCTION f() RETURNS int LANGUAGE plpgsql AS $$ BEGIN \
         CREATE INDEX IF NOT EXISTS k ON t3 (a); INSERT INTO t3 VALUES (2, 2); RETURN 1; END $$",
        "CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
         CREATE INDEX IF NOT EXISTS k ON t5 (a); RETURN NEW; END $$",
        "CREATE TRIGGER tg BEFORE INSERT ON t5 FOR EACH ROW EXECUTE FUNCTION tf()",
        "CREATE PROCEDURE pc() LANGUAGE plpgsql AS $$ BEGIN \
         CREATE INDEX IF NOT EXISTS k ON t6 (a); INSERT INTO t6 VALUES (1, 1); COMMIT; \
         INSERT INTO t6 VALUES (1, 1); END $$",
    ] {
        ok(p, sql);
    }
}

#[test]
fn a_routine_that_skips_replays_to_its_rows() {
    let (dir, copy) = (dir(), dir());
    let server = started(&dir, None);
    let (_follower, follower) = started(&copy, server.1.repl.as_deref());
    make_routines(&mut postgres(&server.1));
    let mut s = mysql(&server.1);
    all(
        &mut s,
        &["CALL p()", "START TRANSACTION", "CALL p2()", "COMMIT"],
    );
    all(
        &mut s,
        &["START TRANSACTION", "CALL p8()", "COMMIT", "CALL pl()"],
    );
    assert_eq!(rows(&mut s, "SELECT f()"), ["1"]);
    all(&mut s, &["INSERT INTO t5 VALUES (1, 1)", BLOCK]);
    assert_eq!(answer(&mut s, "CALL pc()"), Err(1062));
    // the replay has to come by the bodies, not by the rows they wrote
    for call in [
        "CALL p()",
        "CALL p2()",
        "CALL p8()",
        "CALL pl()",
        "CALL pc()",
        BLOCK,
    ] {
        assert!(logged(&dir, call), "{call}");
    }
    let want = [
        "t: PRIMARY!(id) k(a): 1|1",
        "t2: PRIMARY!(id) k(a): 1|1",
        "t3: PRIMARY!(id) k(a): 1|1 2|2",
        "t5: PRIMARY!(id) k(a): 1|1",
        "t6: PRIMARY!(id) k(a): 1|1",
        "t8: k(a): 1|1",
        "t9: PRIMARY!(id) k(a): 1|1",
    ];
    assert_eq!(state(&server.1, IN_ROUTINES), want);
    catches_up(&follower, IN_ROUTINES, &want.map(String::from));
    comes_back(&dir, server, IN_ROUTINES, &want);
}

/// Three sessions make, skip and drop one name at once. The keys they make
/// differ, so a record replayed over other keys than it met shows.
#[test]
fn two_sessions_on_one_name_replay_to_the_same_keys() {
    const SESSIONS: [[&str; 2]; 3] = [
        [
            "CREATE INDEX IF NOT EXISTS `k` ON c (a)",
            "CREATE INDEX IF NOT EXISTS `K` ON c (b)",
        ],
        ["CREATE INDEX `k` ON c (a)", "DROP INDEX `k` ON c"],
        ["DROP INDEX `k` ON c", "CREATE UNIQUE INDEX `k` ON c (b)"],
    ];
    let dir = dir();
    let server = started(&dir, None);
    let mut s = mysql(&server.1);
    exec_ok(&mut s, "CREATE TABLE c (id INT PRIMARY KEY, a INT, b INT)");
    exec_ok(&mut s, "INSERT INTO c VALUES (1, 1, 1)");
    let together = Barrier::new(SESSIONS.len());
    let skips: usize = std::thread::scope(|scope| {
        let running: Vec<_> = (SESSIONS.iter())
            .map(|statements| {
                let (together, addrs) = (&together, &server.1);
                scope.spawn(move || {
                    let mut s = mysql(addrs);
                    let mut skips = 0;
                    for _ in 0..40 {
                        together.wait();
                        for sql in statements {
                            match answer(&mut s, sql) {
                                Ok(notes) => skips += usize::from(notes == 1),
                                Err(code) => assert!([1061, 1091].contains(&code), "{sql}: {code}"),
                            }
                        }
                    }
                    skips
                })
            })
            .collect();
        running.into_iter().map(|r| r.join().unwrap()).sum()
    });
    println!("{skips} of 80 statements skipped");
    assert!(skips > 0, "no statement was skipped, so nothing was tested");
    let made = state(&server.1, &["c"]);
    comes_back(&dir, server, &["c"], &[&made[0]]);
}

/// x1 in a transaction, x2 with `autocommit = 0`, x3 as a temporary table
/// over a permanent one. The sessions stay open.
fn skip_and_build(addrs: &ServerAddrs) -> [TcpStream; 3] {
    let mut open = [mysql(addrs), mysql(addrs), mysql(addrs)];
    for t in ["x1", "x2", "x3"] {
        let made = format!("CREATE TABLE {t} (id INT PRIMARY KEY, a INT, KEY k (a))");
        exec_ok(&mut open[0], &made);
    }
    for (i, begin, build) in [
        (
            0,
            "START TRANSACTION",
            "CREATE INDEX IF NOT EXISTS k2 ON x1 (a)",
        ),
        (1, "SET autocommit = 0", "CREATE INDEX k2 ON x2 (a)"),
    ] {
        let t = ["x1", "x2"][i];
        let s = &mut open[i];
        all(s, &[begin, &format!("INSERT INTO {t} VALUES (1, 1)")]);
        let skipped = format!("CREATE INDEX IF NOT EXISTS `K` ON {t} (a)");
        assert_eq!(answer(s, &skipped), Ok(1));
        all(s, &[&format!("INSERT INTO {t} VALUES (2, 2)")]);
        assert_eq!(answer(s, build), Ok(0));
        all(s, &[&format!("INSERT INTO {t} VALUES (3, 3)")]);
    }
    let s = &mut open[2];
    all(
        s,
        &[
            "CREATE TEMPORARY TABLE x3 (a INT, KEY k (a))",
            "START TRANSACTION",
            "INSERT INTO x3 VALUES (9)",
        ],
    );
    let skipped = "CREATE INDEX IF NOT EXISTS `K` ON x3 (a)";
    assert_eq!(answer(s, skipped), Ok(1));
    all(s, &["CREATE INDEX k2 ON x3 (a)"]);
    assert_eq!(keys(s, "x3"), "k(a) k2(a)");
    open
}

/// The DDL ended x1's transaction; with `autocommit = 0` x2's third row began
/// another, which is still open.
const BUILT: [&str; 3] = [
    "x1: PRIMARY!(id) k(a) k2(a): 1|1 2|2 3|3",
    "x2: PRIMARY!(id) k(a) k2(a): 1|1 2|2",
    "x3: PRIMARY!(id) k(a): ",
];

#[test]
fn a_skip_and_a_build_in_a_transaction_replay() {
    let dir = dir();
    let server = started(&dir, None);
    let _open = skip_and_build(&server.1);
    comes_back(&dir, server, &["x1", "x2", "x3"], &BUILT);
}

#[test]
fn a_follower_skips_it_too() {
    let (dir, copy) = (dir(), dir());
    let (_primary, addrs) = started(&dir, None);
    let (_follower, follower) = started(&copy, addrs.repl.as_deref());
    let _open = skip_and_build(&addrs);
    let tables = ["x1", "x2", "x3"];
    catches_up(&follower, &tables, &state(&addrs, &tables));
    exec_ok(&mut mysql(&addrs), "INSERT INTO x1 VALUES (4, 4)");
    let want = state(&addrs, &tables);
    assert!(want[0].ends_with("3|3 4|4"), "{want:?}");
    catches_up(&follower, &tables, &want);
}

#[test]
fn a_temporary_table_over_a_namesake_replays() {
    let dir = dir();
    let server = started(&dir, None);
    let mut s = mysql(&server.1);
    for t in ["tv", "tt"] {
        let made = format!("CREATE TABLE {t} (id INT PRIMARY KEY, a INT, KEY k (a))");
        exec_ok(&mut s, &made);
        exec_ok(&mut s, &format!("INSERT INTO {t} VALUES (1, 1)"));
    }
    all(
        &mut s,
        &[
            "CREATE TEMPORARY TABLE tv (a INT)",
            "CREATE INDEX k ON tv (a)",
        ],
    );
    let skipped = "CREATE INDEX IF NOT EXISTS `K` ON tv (a)";
    assert_eq!(answer(&mut s, skipped), Ok(1));
    all(
        &mut s,
        &["CREATE INDEX k2 ON tv (a)", "INSERT INTO tv VALUES (7)"],
    );
    assert_eq!(keys(&mut s, "tv"), "k(a) k2(a)");
    // the log behind a checkpoint does not say that the table is temporary
    exec_ok(&mut s, "CREATE TEMPORARY TABLE tt (a INT)");
    ok(&mut postgres(&server.1), "CHECKPOINT");
    let built = "CREATE INDEX IF NOT EXISTS k ON tt (a)";
    assert_eq!(answer(&mut s, built), Ok(0));
    assert_eq!(keys(&mut s, "tt"), "k(a)");
    let want = ["tv: PRIMARY!(id) k(a): 1|1", "tt: PRIMARY!(id) k(a): 1|1"];
    comes_back(&dir, server, &["tv", "tt"], &want);
}
