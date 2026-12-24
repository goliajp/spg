//! `COPY … FROM` with `ON_ERROR set_null` commits every row by itself. Its
//! records said they were inside a transaction the log never opened, so a
//! start after a crash rolled every row back. What each way to run a COPY
//! left must be there after two starts, and on a follower.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;

use crate::common::{ChildGuard, ServerBuilder};
use crate::e2e_copy_freeze_920::{copy, fields, send_query};
use crate::e2e_drop_column_920::{reconnect, start};
use crate::e2e_follower_position_920::{Primary, copied, stop};
use crate::e2e_logical_tx_920::{converged, pair};
use crate::e2e_table_locks_920::{connect, msg, ok, q, unique_dir};

const PAST_ERRORS: &str = "from stdin with (on_error set_null)";
const COPY_DONE: [u8; 5] = [b'c', 0, 0, 0, 4];
const COPY_FAIL: [u8; 6] = [b'f', 0, 0, 0, 5, 0];
/// The second row's `id` is no integer.
const ROWS: &str = "1\ta\nx\tb\n3\tc";

/// Every row, in the order it was numbered, then rows looked up by an index.
fn state(s: &mut TcpStream) -> Vec<Vec<String>> {
    [
        "select * from pk order by id",
        "select * from nk order by n",
        "select id from pk where id = 3",
        "select id from pk where v = 'c'",
        "select id from nk where v = 'c' order by id",
        "select count(*) from pk",
        "select count(*) from nk",
    ]
    .map(|sql| ok(s, sql))
    .to_vec()
}

/// Run `steps` on a new server, kill it, and start it twice: `pk` and `nk`
/// hold the ids `want` each time, and all else is as it was.
fn survives(case: &str, want: (&[&str], &[&str]), steps: impl Fn(&mut TcpStream, &Path)) {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "create table pk (id int primary key, v text)",
        "create index pk_v on pk (v)",
        "create table nk (id int, v text, n serial, at timestamptz default now())",
        "create index nk_v on nk (v)",
    ] {
        ok(&mut s, sql);
    }
    steps(&mut s, &dir);
    let before = state(&mut s);
    for again in 0..3 {
        if again > 0 {
            child.kill().unwrap();
            child.wait().unwrap();
            (child, s) = start(&dir);
        }
        let ids = ["pk", "nk"].map(|t| ok(&mut s, &format!("select id from {t} order by id")));
        assert_eq!(
            (&ids[0][..], &ids[1][..]),
            (&own(want.0)[..], &own(want.1)[..]),
            "{case}, start {again}"
        );
        assert_eq!(state(&mut s), before, "{case}, start {again}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

fn own(ids: &[&str]) -> Vec<String> {
    ids.iter().map(ToString::to_string).collect()
}

fn copies(s: &mut TcpStream, sql: &str, rows: &str, tag: &str) {
    assert_eq!(copy(s, sql, rows).0.as_deref(), Ok(tag), "{sql}");
}

fn into(table: &str) -> String {
    format!("copy {table} (id, v) {PAST_ERRORS}")
}

#[test]
fn rows_copied_past_errors_outside_a_block() {
    survives("stdin", (&["1", "3"], &["1", "3"]), |s, _| {
        copies(s, &into("pk"), ROWS, "COPY 2");
        copies(s, &into("nk"), ROWS, "COPY 2");
    });
    survives("a write after it", (&["1", "30"], &["3"]), |s, _| {
        copies(s, &into("pk"), ROWS, "COPY 2");
        copies(s, &into("nk"), ROWS, "COPY 2");
        ok(s, "update pk set id = 30 where v = 'c'");
        ok(s, "delete from nk where v = 'a'");
    });
    survives(
        "a block after it",
        (&["1", "3", "4"], &["1", "3"]),
        |s, _| {
            copies(s, &into("pk"), ROWS, "COPY 2");
            copies(s, &into("nk"), ROWS, "COPY 2");
            for sql in ["begin", "insert into pk values (4, 'd')", "commit"] {
                ok(s, sql);
            }
            for sql in ["begin", "delete from nk", "rollback"] {
                ok(s, sql);
            }
        },
    );
    survives("json", (&["1", "3"], &[]), |s, _| {
        let sql = "copy pk from stdin with (format json, on_error set_null)";
        let rows = "{\"id\":1,\"v\":\"a\"}\n{\"id\":\"x\",\"v\":\"b\"}\n{\"id\":3,\"v\":\"c\"}";
        copies(s, sql, rows, "COPY 2");
    });
    survives("a file", (&["1", "3"], &["1", "3"]), |s, dir| {
        let path = dir.join("rows.txt");
        std::fs::write(&path, format!("{ROWS}\n")).unwrap();
        for t in ["pk", "nk"] {
            let from = format!("copy {t} (id, v) from '{}'", path.display());
            ok(s, &format!("{from} with (on_error set_null)"));
        }
    });
}

#[test]
fn rows_copied_past_errors_inside_a_block() {
    let good = "1\ta\n3\tc";
    survives("commit", (&["1", "3"], &["1", "3", "9"]), |s, _| {
        ok(s, "begin");
        ok(s, "insert into nk (id, v) values (9, 'z')");
        copies(s, &into("pk"), good, "COPY 2");
        copies(s, &into("nk"), good, "COPY 2");
        ok(s, "commit");
    });
    survives("rollback", (&["7"], &["7"]), |s, _| {
        copies(s, &into("pk"), "7\tg", "COPY 1");
        copies(s, &into("nk"), "7\tg", "COPY 1");
        ok(s, "begin");
        copies(s, &into("pk"), good, "COPY 2");
        copies(s, &into("nk"), good, "COPY 2");
        ok(s, "rollback");
    });
    survives("left open", (&[], &["1", "3"]), |s, dir| {
        copies(s, &into("nk"), good, "COPY 2");
        let mut open = reconnect(dir);
        ok(&mut open, "begin");
        copies(&mut open, &into("pk"), good, "COPY 2");
        // open until the kill: closing it would log its ROLLBACK
        std::mem::forget(open);
    });
    survives("a script's block", (&["1", "3"], &["9"]), |s, _| {
        let sql = format!(
            "insert into nk (id, v) values (9, 'z'); {}; update pk set v = v",
            into("pk")
        );
        copies(s, &sql, good, "UPDATE 2");
    });
}

#[test]
fn a_copy_in_one_transaction_that_fails_leaves_no_row() {
    for option in ["", " with (on_error ignore, reject_limit 1)"] {
        let sql = |t: &str| format!("copy {t} (id, v) from stdin{option}");
        survives(option, (&["1", "3"], &["1", "3"]), |s, _| {
            // more bad rows than either form goes past
            for t in ["pk", "nk"] {
                copy(s, &sql(t), "5\te\nx\tb\ny\tb").0.unwrap_err();
                copies(s, &sql(t), "1\ta\n3\tc", "COPY 2");
            }
        });
    }
}

/// Send `data`, then `end`, as one COPY; the code it is refused with.
fn refused(s: &mut TcpStream, sql: &str, data: &[u8], end: &[u8]) -> String {
    send_query(s, sql);
    assert_eq!(msg(s).0, b'G', "{sql}");
    let mut out = vec![b'd'];
    out.extend_from_slice(&((data.len() + 4) as u32).to_be_bytes());
    out.extend_from_slice(data);
    out.extend_from_slice(end);
    s.write_all(&out).unwrap();
    let (ty, body) = msg(s);
    assert_eq!((ty, msg(s).0), (b'E', b'Z'), "{sql}");
    fields(&body)[&b'C'].clone()
}

#[test]
fn rows_copied_past_errors_stay_when_the_copy_fails_later() {
    for (case, data, end) in [
        ("CopyFail", &b"1\ta\nx\tb\n3\tc\n"[..], &COPY_FAIL[..]),
        ("not UTF-8", b"1\ta\n3\tc\n4\t\xff\n5\te\n", &COPY_DONE),
    ] {
        survives(case, (&["1", "3"], &["1", "3"]), |s, _| {
            for t in ["pk", "nk"] {
                refused(s, &into(t), data, end);
            }
        });
    }
}

/// A server whose second fsync fails, the first being that of `t`.
fn second_fsync_fails() -> (ChildGuard, String, TcpStream) {
    let dir = unique_dir();
    let (raw, addrs) = ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .env("SPG_FAIL_FSYNC_AT", "2")
        .spawn();
    let addr = addrs.pgwire.unwrap();
    let mut s = connect(&addr);
    ok(&mut s, "create table t (id int, v text)");
    (ChildGuard(raw), addr, s)
}

#[test]
fn rows_copied_past_errors_are_flushed_when_the_copy_fails() {
    for (data, end) in [
        (&b"1\ta\n"[..], &COPY_FAIL[..]),
        (b"1\ta\n2\t\xff\n", &COPY_DONE),
        (b"1\ta\n", b"Q\0\0\0\x04"),
    ] {
        let (_guard, _, mut s) = second_fsync_fails();
        assert_eq!(refused(&mut s, &into("t"), data, end), "53100", "{end:?}");
        assert_eq!(ok(&mut s, "select id from t"), ["1"], "{end:?}");
    }
}

/// No answer goes to a client that left; the server has had its one failed
/// fsync when the next write needs one.
#[test]
fn rows_copied_past_errors_are_flushed_when_the_client_goes_away() {
    let (_guard, addr, mut s) = second_fsync_fails();
    send_query(&mut s, &into("t"));
    assert_eq!(msg(&mut s).0, b'G');
    s.write_all(b"d\0\0\0\x081\ta\n").unwrap();
    s.shutdown(std::net::Shutdown::Write).unwrap();
    s.read_to_end(&mut vec![]).unwrap();
    let mut other = connect(&addr);
    assert_eq!(ok(&mut other, "select id from t"), ["1"]);
    ok(&mut other, "insert into t values (2, 'b')");
}

#[test]
fn a_follower_gets_the_rows_copied_past_errors() {
    let mut p = Primary::new();
    let mut f = p.follower(&unique_dir(), &[]);
    copied(&mut f);
    copies(
        &mut p.s,
        &format!("copy pk {PAST_ERRORS}"),
        "3\t3\nx\t4\n5\t5",
        "COPY 2",
    );
    copies(
        &mut p.s,
        &format!("copy nk {PAST_ERRORS}"),
        "3\nx\n5",
        "COPY 2",
    );
    p.followed_by(&mut f, "live");
    let looked_up = "select n from pk where id = 5";
    assert_eq!(q(&mut f.s, looked_up), Ok(vec!["5".into()]));
    for start in ["first", "second"] {
        f = p.follower(&stop(f), &[]);
        p.followed_by(&mut f, start);
        assert_eq!(q(&mut f.s, looked_up), Ok(vec!["5".into()]));
    }
}

#[test]
fn a_subscriber_gets_the_rows_copied_past_errors() {
    let mut x = pair("copy", &["create table t (id int)"], "t");
    let sql = format!("copy t {PAST_ERRORS}");
    copies(&mut x.publisher, &sql, "1\nx\n3", "COPY 2");
    ok(&mut x.publisher, "insert into t values (99)");
    let listing = "select id from t order by id";
    assert_eq!(converged(&mut x.subscriber, listing, "99"), "1 3 99");
}
