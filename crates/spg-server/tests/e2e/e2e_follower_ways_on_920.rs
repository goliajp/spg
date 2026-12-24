//! What a follower does with a record it cannot apply, beside waiting: what
//! an operator is told, what a start without a primary changes, and what
//! ends by itself.

use std::path::Path;
use std::time::Duration;

use crate::common::wait_until;
use crate::e2e_database_listing_900::open;
use crate::e2e_follower_position_920::{EXIT_AT, Primary, alone, copied, exit_code, stop};
use crate::e2e_follower_refused_record_920::{
    BOTH_WAYS, Heard, NEW_COPY, X, stopped_at, written_alone,
};
use crate::e2e_table_locks_920::{connect, q, unique_dir};

const CREATE_X: &str = "CREATE TABLE x (i int)";

/// The first half of a transaction, logged for its CREATE TABLE.
const OPEN: [&str; 3] = [
    "BEGIN",
    "CREATE TABLE a (i int)",
    "INSERT INTO nk VALUES (7)",
];

/// The record collides outside a transaction while another session of the
/// primary has one half sent: the start that would remove the object ends
/// that one, so only a new copy is offered, and is made when it is started
/// alone all the same.
#[test]
fn another_open_transaction_is_not_ended_by_the_advice() {
    // met in the stream, or by a start in its log
    for logged in [false, true] {
        let mut p = Primary::new();
        let dir = written_alone(&mut p, CREATE_X);
        let mut a = connect(&p.pg);
        for sql in OPEN {
            q(&mut a, sql).unwrap();
        }
        p.run(CREATE_X);
        if logged {
            let mut f = Heard::start(&dir, &p.repl, &[(EXIT_AT, "logged:1")]);
            assert_eq!(exit_code(&mut f.child), Some(86), "{}", f.read());
        }
        let f = Heard::start(&dir, &p.repl, &[]);
        f.refused();
        let said = f.read();
        let cut = said.contains("cutting the follower's log");
        assert_eq!(cut, logged, "{said}");
        assert!(
            said.contains(NEW_COPY) && !said.contains(BOTH_WAYS),
            "{said}"
        );
        drop(f);

        alone(&dir, "DROP TABLE x");
        for sql in ["INSERT INTO nk VALUES (8)", "COMMIT"] {
            q(&mut a, sql).unwrap();
        }
        let mut f = p.follower(&dir, &[]);
        p.followed_by(&mut f, "after a start alone");
        let there = q(&mut f.s, "SELECT count(*) FROM a");
        assert_eq!(there, Ok(vec!["0".into()]));
    }
}

/// The copy itself holds a transaction the primary has open, and no record
/// behind it was logged: a start alone ends that transaction too.
#[test]
fn a_start_alone_does_not_halve_a_transaction_of_the_copy() {
    let mut p = Primary::new();
    let mut a = connect(&p.pg);
    for sql in OPEN {
        q(&mut a, sql).unwrap();
    }
    let dir = unique_dir();
    let mut f = Heard::start(&dir, &p.repl, &[(EXIT_AT, "frame:1")]);
    let ended = wait_until(Duration::from_secs(20), || {
        p.run("INSERT INTO nk VALUES (2)");
        f.child.0.try_wait().unwrap().is_some()
    });
    assert!(ended, "{}", f.read());
    alone(&dir, "CREATE TABLE mine (i int)");
    for sql in ["INSERT INTO nk VALUES (8)", "COMMIT"] {
        q(&mut a, sql).unwrap();
    }
    let mut f = p.follower(&dir, &[]);
    p.followed_by(&mut f, "after a start alone");
}

/// A start alone passes over a record of the primary's: following it again
/// does not go on behind that one, whether or not the start wrote anything.
#[test]
fn a_start_alone_that_passes_a_record_over_ends_in_a_new_copy() {
    for writes in [false, true] {
        let mut p = Primary::new();
        let then = [
            CREATE_X,
            "INSERT INTO x VALUES (1)",
            "INSERT INTO nk VALUES (2)",
        ];
        let dir = stopped_at(&mut p, CREATE_X, &then);
        // the primary's first log is gone in the second round
        if writes {
            p.run("CHECKPOINT");
        }
        alone(&dir, if writes { "DROP TABLE x" } else { "SELECT 1" });
        let mut f = p.follower(&dir, &[]);
        let mut had = (Ok(Vec::new()), Ok(Vec::new()));
        let nk = "SELECT string_agg(id::text, ',' ORDER BY id) FROM nk";
        let same = wait_until(Duration::from_secs(20), || {
            had = (q(&mut f.s, nk), q(&mut f.s, X));
            had == (Ok(vec!["1,2".into()]), Ok(vec!["1".into()]))
        });
        assert!(same, "writes {writes}: {had:?}");
    }
}

fn altered(f: &mut std::net::TcpStream) -> Result<Vec<String>, String> {
    q(
        f,
        "SELECT count(*) FROM pg_attribute WHERE attrelid = 'nk'::regclass AND attname = 'extra'",
    )
}

fn started(p: &mut Primary, dir: &Path) -> (Heard, String) {
    let mut f = p.follower(dir, &[]);
    copied(&mut f);
    stop(f);
    let f = Heard::start(dir, &p.repl, &[]);
    let pg = f.pg();
    (f, pg)
}

/// A lock a client of the follower holds is no reason to stop for good: the
/// record is tried again, and no other client waits behind it meanwhile.
#[test]
fn a_record_that_waits_for_a_client_is_applied_when_that_one_is_done() {
    for (held, sql) in [
        (
            "BEGIN; SELECT count(*) FROM nk",
            "ALTER TABLE nk ADD COLUMN extra int",
        ),
        (
            "BEGIN; SELECT count(*) FROM nk",
            "BEGIN; INSERT INTO nk VALUES (2); ALTER TABLE nk ADD COLUMN extra int; COMMIT",
        ),
        (
            "BEGIN; SELECT count(*) FROM nk",
            "DO $$ BEGIN LOCK TABLE nk IN ACCESS EXCLUSIVE MODE NOWAIT; \
             EXECUTE 'ALTER TABLE nk ADD COLUMN extra int'; END $$",
        ),
        (
            "BEGIN; SELECT pg_advisory_xact_lock(5)",
            "DO $$ BEGIN PERFORM pg_advisory_xact_lock(5); \
             EXECUTE 'ALTER TABLE nk ADD COLUMN extra int'; END $$",
        ),
    ] {
        let mut p = Primary::new();
        let dir = unique_dir();
        let (f, pg) = started(&mut p, &dir);
        let mut holder = connect(&pg);
        q(&mut holder, held).unwrap();
        let mut second = connect(&pg);
        q(&mut second, "SET statement_timeout = '5s'").unwrap();
        p.run(sql);
        let tried = wait_until(Duration::from_secs(20), || {
            f.read().matches("follower error: apply rejected").count() >= 2
                || f.read().contains("cannot be applied")
        });
        assert!(tried, "{sql}: {}", f.read());

        let read = q(&mut second, "BEGIN; SELECT count(*) FROM nk");
        assert_eq!(read, Ok(vec!["1".into()]), "{sql}");
        let waits = q(
            &mut second,
            "SELECT count(*) FROM pg_locks WHERE NOT granted",
        );
        assert_eq!(waits, Ok(vec!["0".into()]), "{sql}");
        q(&mut second, "COMMIT").unwrap();

        q(&mut holder, "COMMIT").unwrap();
        let there = wait_until(Duration::from_secs(20), || {
            altered(&mut second) == Ok(vec!["1".into()])
        });
        assert!(there, "{sql}: {}", f.read());
        let mut f = f.follower(&dir);
        p.followed_by(&mut f, sql);
        let mut f = p.follower(&stop(f), &[]);
        p.followed_by(&mut f, sql);
    }
}

/// A client in the database the primary drops: the same.
#[test]
fn a_database_in_use_is_dropped_when_its_client_is_gone() {
    let mut p = Primary::new();
    p.run("CREATE DATABASE other");
    let dir = unique_dir();
    let (f, pg) = started(&mut p, &dir);
    let client = open(&pg, "other");
    p.run("DROP DATABASE other");
    let tried = wait_until(Duration::from_secs(20), || {
        f.read().matches("follower error: apply rejected").count() >= 2
            || f.read().contains("cannot be applied")
    });
    assert!(tried, "{}", f.read());
    drop(client);
    let mut f = f.follower(&dir);
    p.followed_by(&mut f, "the client is gone");
    let left = q(
        &mut f.s,
        "SELECT count(*) FROM pg_database WHERE datname = 'other'",
    );
    assert_eq!(left, Ok(vec!["0".into()]));
}

/// Clients and the primary's transaction wait for each other: the clients
/// give way.
#[test]
fn a_deadlock_with_a_client_ends_with_the_client() {
    let mut p = Primary::new();
    let dir = unique_dir();
    let (f, pg) = started(&mut p, &dir);
    let mut clients = [connect(&pg), connect(&pg)];
    for client in &mut clients {
        q(client, "SET statement_timeout = '20s'").unwrap();
        q(client, "BEGIN; SELECT count(*) FROM uk").unwrap();
    }
    p.run(
        "BEGIN; ALTER TABLE nk ADD COLUMN extra int; ALTER TABLE uk ADD COLUMN extra int; COMMIT",
    );
    let tried = wait_until(Duration::from_secs(20), || {
        f.read().matches("follower error: ").count() >= 2
    });
    assert!(tried, "{}", f.read());
    // the second asks while the record still waits in the first one's cycle
    for client in &mut clients {
        let e = q(client, "SELECT count(*) FROM nk").unwrap_err();
        assert!(e.starts_with("40P01"), "{e}");
    }
    let mut f = f.follower(&dir);
    p.followed_by(&mut f, "the deadlock");
    assert_eq!(altered(&mut f.s), Ok(vec!["1".into()]));
}

/// A transaction that cannot go on holds nothing its readers wait for, over
/// a restart as well.
#[test]
fn a_refused_transaction_keeps_no_reader_waiting() {
    let mut p = Primary::new();
    let dir = written_alone(&mut p, CREATE_X);
    let f = Heard::start(&dir, &p.repl, &[]);
    p.run("BEGIN; ALTER TABLE nk ADD COLUMN extra int; CREATE TABLE x (i int); COMMIT");
    reads_on(&f);
    drop(f);
    reads_on(&Heard::start(&dir, &p.repl, &[]));
}

fn reads_on(f: &Heard) {
    f.refused();
    let mut s = connect(&f.pg());
    q(&mut s, "SET statement_timeout = '5s'").unwrap();
    let nk = "SELECT count(*) FROM nk";
    assert_eq!(q(&mut s, nk), Ok(vec!["1".into()]), "{}", f.read());
    assert_eq!(altered(&mut s), Ok(vec!["0".into()]));
}
