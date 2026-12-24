//! `COPY … WITH (ON_ERROR set_null)` drops a row that is bad. A row that
//! only had to wait for another transaction's lock was dropped too, and the
//! COPY answered `COPY n` without a word. It ends the COPY, as under
//! `ON_ERROR ignore`, and its session is in no lock's queue afterwards.

use std::net::TcpStream;
use std::path::Path;
use std::process::Child;
use std::time::Duration;

use crate::common::wait_until;
use crate::e2e_copy_freeze_920::{copy, send_query};
use crate::e2e_drop_column_920::{reconnect, start};
use crate::e2e_table_locks_920::{ok, q, read_reply, unique_dir};

const SET_NULL: &str = "on_error set_null";
const REFUSED: &str = "42000 row is locked by another transaction";

/// What another transaction holds, and the ids of the three rows below that
/// `t` has after a COPY outside a block: those in front of the refused one.
struct Held {
    what: &'static str,
    setup: &'static [&'static str],
    by: &'static str,
    stored: &'static [&'static str],
}

/// The second row has to wait; for the table, the first one.
const HELD: [Held; 4] = [
    Held {
        what: "a key",
        setup: &[],
        by: "insert into t values (2, 9)",
        stored: &["1"],
    },
    Held {
        what: "a foreign key's parent row",
        setup: &[],
        by: "delete from parent where k = 20",
        stored: &["1"],
    },
    Held {
        what: "the table",
        setup: &[],
        by: "alter table t add column z int",
        stored: &[],
    },
    Held {
        what: "a row a trigger locks",
        setup: &[
            "create table l (id int primary key)",
            "insert into l values (2)",
            "create function f() returns trigger language plpgsql as $$ begin \
             perform 1 from l where id = new.id for update; return new; end $$",
            "create trigger tg before insert on t for each row execute function f()",
        ],
        by: "update l set id = id",
        stored: &["1"],
    },
];

const ROWS: &str = "1\t10\n2\t20\n3\t30";
const JSON: &str = "{\"id\":1,\"v\":10}\n{\"id\":2,\"v\":20}\n{\"id\":3,\"v\":30}";

fn tables(s: &mut TcpStream) {
    all(
        s,
        &[
            "create table parent (k int primary key)",
            "insert into parent values (9), (10), (20), (30)",
            "create table t (id int primary key, v int references parent)",
            "create index t_v on t (v)",
        ],
    );
}

fn all(s: &mut TcpStream, steps: &[&str]) {
    for sql in steps {
        ok(s, sql);
    }
}

fn holding(dir: &Path, sql: &str) -> TcpStream {
    let mut a = reconnect(dir);
    ok(&mut a, "begin");
    ok(&mut a, sql);
    a
}

fn ids(s: &mut TcpStream) -> Vec<String> {
    let scanned = ok(s, "select id from t order by id");
    let found = ok(s, "select id from t where v in (10, 20, 30) order by id");
    assert_eq!(scanned, found, "by index");
    scanned
}

fn waiting(s: &mut TcpStream, pid: &str) -> Vec<String> {
    let sql = format!("select locktype, mode from pg_locks where pid = {pid} and not granted");
    ok(s, &sql)
}

fn pid(s: &mut TcpStream) -> String {
    ok(s, "select pg_backend_pid()").remove(0)
}

/// Killed and started twice, `t` holds `want` each time.
fn survives(dir: &Path, mut child: Child, want: &[&str], case: &str) {
    for again in 1..3 {
        child.kill().unwrap();
        child.wait().unwrap();
        let mut s;
        (child, s) = start(dir);
        assert_eq!(ids(&mut s), want, "{case}, start {again}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

fn into_t(json: bool) -> (String, &'static str) {
    if json {
        let sql = format!("copy t from stdin with (format json, {SET_NULL})");
        (sql, JSON)
    } else {
        (format!("copy t (id, v) from stdin with ({SET_NULL})"), ROWS)
    }
}

/// Each row commits by itself: the ones in front of the refused row stay.
#[test]
fn a_row_that_must_wait_ends_a_copy_past_errors_outside_a_block() {
    for held in &HELD {
        for json in [false, true] {
            let case = format!("{}, json {json}", held.what);
            let dir = unique_dir();
            let (child, mut s) = start(&dir);
            tables(&mut s);
            all(&mut s, held.setup);
            let me = pid(&mut s);
            let mut a = holding(&dir, held.by);
            let (sql, rows) = into_t(json);
            assert_eq!(
                copy(&mut s, &sql, rows),
                (Err(REFUSED.into()), b'I'),
                "{case}"
            );
            assert_eq!(waiting(&mut a, &me), [""; 0], "{case}");
            ok(&mut a, "rollback");
            assert_eq!(ids(&mut a), held.stored, "{case}");
            survives(&dir, child, held.stored, &case);
        }
    }
}

/// The refusal fails the block, which takes back every row of the COPY.
#[test]
fn a_row_that_must_wait_fails_the_block_of_a_copy_past_errors() {
    for held in &HELD {
        for json in [false, true] {
            let case = format!("{}, json {json}", held.what);
            let dir = unique_dir();
            let (child, mut s) = start(&dir);
            tables(&mut s);
            all(&mut s, held.setup);
            ok(&mut s, "insert into t values (7, 30)");
            let mut a = holding(&dir, held.by);
            ok(&mut s, "begin");
            let (sql, rows) = into_t(json);
            assert_eq!(
                copy(&mut s, &sql, rows),
                (Err(REFUSED.into()), b'E'),
                "{case}"
            );
            assert!(q(&mut s, "select 1").unwrap_err().starts_with("25P02"));
            ok(&mut s, "commit");
            ok(&mut a, "rollback");
            assert_eq!(ids(&mut a), ["7"], "{case}");
            survives(&dir, child, &["7"], &case);
        }
    }
}

#[test]
fn a_file_with_a_row_that_must_wait_ends_its_copy() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    tables(&mut s);
    let path = dir.join("rows.txt");
    std::fs::write(&path, format!("{ROWS}\n")).unwrap();
    let mut a = holding(&dir, HELD[0].by);
    let sql = format!("copy t from '{}' with ({SET_NULL})", path.display());
    assert_eq!(q(&mut s, &sql), Err(REFUSED.into()));
    ok(&mut a, "rollback");
    assert_eq!(ids(&mut a), ["1"]);
    survives(&dir, child, &["1"], "a file");
}

/// A bad value, a stored key, a missing parent: the row's own fault, while
/// another transaction holds a key none of the rows has.
#[test]
fn a_bad_row_is_still_dropped() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    tables(&mut s);
    let mut a = holding(&dir, "insert into t values (99, 9)");
    let (sql, _) = into_t(false);
    let rows = "1\t10\nx\t10\n1\t20\n4\t44\n\\N\t10\n5\n3\t30";
    assert_eq!(copy(&mut s, &sql, rows), (Ok("COPY 2".into()), b'I'));
    let (sql, _) = into_t(true);
    let rows = "{\"id\":\"x\",\"v\":10}\n{\"id\":1,\"v\":20}\n{\"id\":6,\"v\":20}";
    assert_eq!(copy(&mut s, &sql, rows), (Ok("COPY 1".into()), b'I'));
    ok(&mut a, "rollback");
    assert_eq!(ids(&mut a), ["1", "3", "6"]);
    survives(&dir, child, &["1", "3", "6"], "bad rows");
}

/// The COPY's session stays idle; a third one alters and locks the table.
/// In a block with a savepoint nothing but the refusal itself takes the
/// request out, whatever `ON_ERROR` says.
#[test]
fn a_refused_copy_leaves_no_request_for_the_table() {
    for (block, with) in [
        (&[][..], SET_NULL),
        (&["begin", "savepoint a"], SET_NULL),
        (&["begin", "savepoint a"], "on_error ignore"),
        (&["begin", "savepoint a"], "on_error stop"),
    ] {
        let case = format!("{block:?}, {with}");
        let dir = unique_dir();
        let (mut child, mut s) = start(&dir);
        tables(&mut s);
        let me = pid(&mut s);
        let mut a = holding(&dir, "alter table t add column z int");
        all(&mut s, block);
        let sql = format!("copy t (id, v) from stdin with ({with})");
        assert_eq!(copy(&mut s, &sql, ROWS).0, Err(REFUSED.into()), "{case}");
        assert_eq!(waiting(&mut a, &me), [""; 0], "{case}, held");
        ok(&mut a, "commit");
        assert_eq!(waiting(&mut a, &me), [""; 0], "{case}, free");
        let mut third = reconnect(&dir);
        ok(&mut third, "set lock_timeout = '3s'");
        for sql in [
            "alter table t add column w int",
            "begin",
            "lock table t in access exclusive mode",
            "commit",
        ] {
            assert_eq!(q(&mut third, sql), Ok(vec![]), "{case}: {sql}");
        }
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

/// Send `sql`, which has to wait for another transaction, and see it wait.
fn sent_and_waits(s: &mut TcpStream, watch: &mut TcpStream, sql: &str) {
    let me = pid(s);
    send_query(s, sql);
    let waits = || !waiting(watch, &me).is_empty();
    assert!(wait_until(Duration::from_secs(20), waits), "{sql}");
}

/// The COPY's transaction has waited before the other one did, so it is the
/// one a deadlock aborts.
#[test]
fn a_deadlock_ends_a_copy_past_errors() {
    for json in [false, true] {
        let dir = unique_dir();
        let (mut child, mut s) = start(&dir);
        tables(&mut s);
        let mut watch = reconnect(&dir);
        let mut first = holding(&dir, "insert into t values (3, 9)");
        ok(&mut s, "begin");
        sent_and_waits(&mut s, &mut watch, "insert into t values (3, 30)");
        ok(&mut first, "rollback");
        assert_eq!(read_reply(&mut s), Ok(vec![]));
        let mut a = holding(&dir, "insert into t values (2, 9)");
        sent_and_waits(&mut a, &mut watch, "insert into t values (3, 9)");
        let (sql, rows) = into_t(json);
        let lost = (Err("40P01 deadlock detected".into()), b'E');
        assert_eq!(copy(&mut s, &sql, rows), lost, "json {json}");
        ok(&mut s, "rollback");
        assert_eq!(read_reply(&mut a), Ok(vec![]));
        ok(&mut a, "commit");
        assert_eq!(ok(&mut a, "select id from t order by id"), ["2", "3"]);
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

/// The wait ends inside a savepoint: what the block holds from before it
/// stays held until the COMMIT, as after a `lock_timeout` in PostgreSQL.
#[test]
fn a_wait_that_ends_in_a_savepoint_leaves_the_blocks_locks() {
    let copied = |with: &str| format!("copy t (id, v) from stdin with ({with})");
    for (sql, with_rows) in [
        (copied(SET_NULL), true),
        (copied("on_error ignore"), true),
        (copied("on_error stop"), true),
        ("insert into t values (2, 20)".into(), false),
    ] {
        let dir = unique_dir();
        let (child, mut s) = start(&dir);
        tables(&mut s);
        all(
            &mut s,
            &[
                "create table x (id int)",
                "create table y (id int primary key)",
                "insert into y values (1)",
                "set lock_timeout = '500ms'",
            ],
        );
        let mut a = holding(&dir, HELD[0].by);
        let mut third = reconnect(&dir);
        ok(&mut third, "set lock_timeout = '500ms'");
        all(
            &mut s,
            &[
                "begin",
                "insert into x values (1)",
                "select id from y for update",
                "select pg_advisory_xact_lock(166)",
                "savepoint a",
            ],
        );
        let ended = if with_rows {
            copy(&mut s, &sql, ROWS).0.unwrap_err()
        } else {
            q(&mut s, &sql).unwrap_err()
        };
        let timeout = "55P03 canceling statement due to lock timeout";
        let want = if with_rows { REFUSED } else { timeout };
        assert_eq!(ended, want, "{sql}");
        for step in ["", "rollback to a"] {
            if !step.is_empty() {
                ok(&mut s, step);
            }
            let alter = q(&mut third, "alter table x add column w int");
            assert_eq!(alter, Err(timeout.into()), "{sql}; {step}");
            let row = q(&mut third, "select id from y for update");
            assert_eq!(row, Err(timeout.into()), "{sql}; {step}");
            let advisory = ok(&mut third, "select pg_try_advisory_xact_lock(166)");
            assert_eq!(advisory, ["f"], "{sql}; {step}");
        }
        ok(&mut s, "commit");
        ok(&mut a, "rollback");
        for (sql, answer) in [
            ("alter table x add column w int", &[][..]),
            ("select id from y for update", &["1"]),
            ("select pg_try_advisory_xact_lock(166)", &["t"]),
            ("select id from x where w is null", &["1"]),
        ] {
            assert_eq!(ok(&mut third, sql), answer, "{sql}");
        }
        survives(&dir, child, &[], &sql);
    }
}
