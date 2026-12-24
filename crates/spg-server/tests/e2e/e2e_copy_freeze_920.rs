//! 9.2.0 — `COPY … FROM … FREEZE` is refused where PostgreSQL 18.6 refuses
//! it: unless the table was created, truncated or rewritten in the current
//! subtransaction (55000), while a cursor is open (25000), on a partitioned
//! table (0A000), and on a COPY TO (22023). SPG read the option and dropped
//! it. A refusal comes after the CopyInResponse, as there, and aborts the
//! transaction block it is in. Expected values are PostgreSQL 18.6's.

use std::collections::BTreeMap;
use std::io::Write;
use std::net::TcpStream;

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, msg, ok, q, unique_dir};

const NOT_NEW: &str = "55000 cannot perform COPY FREEZE because the table was not created or \
                       truncated in the current subtransaction";
const COPIED: Result<&str, &str> = Ok("COPY 1");

pub(crate) fn send_query(s: &mut TcpStream, sql: &str) {
    let mut out = vec![b'Q'];
    out.extend_from_slice(&((sql.len() + 5) as u32).to_be_bytes());
    out.extend_from_slice(sql.as_bytes());
    out.push(0);
    s.write_all(&out).unwrap();
}

pub(crate) fn fields(body: &[u8]) -> BTreeMap<u8, String> {
    body.split(|&b| b == 0)
        .filter(|f| !f.is_empty())
        .map(|f| (f[0], String::from_utf8_lossy(&f[1..]).into_owned()))
        .collect()
}

/// A COPY FROM STDIN of one row: the CopyInResponse first, then its tag or
/// its error as `CODE message`, and the status the ReadyForQuery reports.
pub(crate) fn copy(s: &mut TcpStream, sql: &str, row: &str) -> (Result<String, String>, u8) {
    send_query(s, sql);
    // the tags of what a script runs before its COPY come first
    let (ty, body) = loop {
        let m = msg(s);
        if m.0 != b'C' {
            break m;
        }
    };
    assert_eq!(ty, b'G', "{sql}: {:?}", fields(&body));
    let data = format!("{row}\n");
    let mut out = vec![b'd'];
    out.extend_from_slice(&((data.len() + 4) as u32).to_be_bytes());
    out.extend_from_slice(data.as_bytes());
    out.extend_from_slice(&[b'c', 0, 0, 0, 4]);
    s.write_all(&out).unwrap();
    let mut answer = None;
    loop {
        let (ty, body) = msg(s);
        match ty {
            b'C' => answer = Some(Ok(String::from_utf8_lossy(&body[..body.len() - 1]).into())),
            b'E' => {
                let f = fields(&body);
                answer = Some(Err(format!("{} {}", f[&b'C'], f[&b'M'])));
            }
            b'Z' => return (answer.expect(sql), body[0]),
            _ => {}
        }
    }
}

fn copied(s: &mut TcpStream, sql: &str, row: &str) -> Result<String, String> {
    copy(s, sql, row).0
}

fn assert_copy(s: &mut TcpStream, sql: &str, want: Result<&str, &str>) {
    let got = copied(s, sql, "1");
    assert_eq!(got.as_deref().map_err(String::as_str), want, "{sql}");
}

#[test]
fn freeze_needs_a_table_new_in_this_subtransaction() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let s = &mut s;
    ok(s, "create table f1 (n int)");
    ok(s, "create index f1_n on f1 (n)");
    let into_f1 = "copy f1 from stdin with (freeze)";
    assert_eq!(copy(s, into_f1, "1"), (Err(NOT_NEW.into()), b'I'));
    assert_eq!(
        copy(s, "copy f1 from stdin freeze", "1"),
        (Err(NOT_NEW.into()), b'I')
    );
    // the refusal aborts the block
    ok(s, "begin");
    assert_eq!(copy(s, into_f1, "1"), (Err(NOT_NEW.into()), b'E'));
    assert!(q(s, "select 1").unwrap_err().starts_with("25P02"));
    ok(s, "rollback");
    ok(s, "begin");
    ok(s, "create table f2 (n int)");
    assert_eq!(
        copy(s, "copy f2 from stdin with (freeze)", "3"),
        (Ok("COPY 1".into()), b'T')
    );
    ok(s, "commit");
    assert_eq!(ok(s, "select n from f2"), ["3"]);
    for sql in ["begin", "truncate f1"] {
        ok(s, sql);
    }
    assert_copy(s, into_f1, COPIED);
    assert_copy(s, "copy f1 from stdin freeze", COPIED);
    ok(s, "commit");
    assert_eq!(ok(s, "select count(*) from f1"), ["2"]);
    // savepoints: what a subtransaction made new is new in the one around
    // it once released, and not new once rolled back
    for (steps, table, want) in [
        (&["truncate f1", "savepoint a"][..], "f1", Err(NOT_NEW)),
        (&["savepoint a", "truncate f1", "release a"], "f1", COPIED),
        (
            &["truncate f1", "savepoint a", "truncate f1", "rollback to a"],
            "f1",
            Err(NOT_NEW),
        ),
        (
            &["savepoint a", "truncate f1", "rollback to a"],
            "f1",
            Err(NOT_NEW),
        ),
        (
            &[
                "create table h (n int)",
                "savepoint a",
                "truncate h",
                "rollback to a",
                "release a",
            ],
            "h",
            COPIED,
        ),
        (
            &[
                "create table h (n int)",
                "savepoint a",
                "savepoint b",
                "truncate h",
                "release b",
            ],
            "h",
            COPIED,
        ),
        (
            &["create table h (n int)", "savepoint a"],
            "h",
            Err(NOT_NEW),
        ),
        // ROLLBACK TO starts a new subtransaction
        (
            &["create table h (n int)", "savepoint a", "rollback to a"],
            "h",
            Err(NOT_NEW),
        ),
        // a rewrite gives the table new storage; a plain new column or a
        // REINDEX does not
        (&["alter table f1 alter column n type bigint"], "f1", COPIED),
        (&["alter table f1 alter column n type text"], "f1", COPIED),
        (&["alter table f1 add column m int"], "f1 (n)", Err(NOT_NEW)),
        (
            &["alter table f1 add column k int default 5"],
            "f1 (n)",
            Err(NOT_NEW),
        ),
        (
            &["alter table f1 add column r float8 default random()"],
            "f1 (n)",
            COPIED,
        ),
        (
            &["alter table f1 add column g int generated always as (n * 2) stored"],
            "f1 (n)",
            COPIED,
        ),
        (&["alter table f1 add column s serial"], "f1 (n)", COPIED),
        (&["cluster f1 using f1_n"], "f1", COPIED),
        (&["reindex table f1"], "f1", Err(NOT_NEW)),
        (
            &["truncate f1", "alter table f1 rename to f1x"],
            "f1x",
            COPIED,
        ),
        (&["create table f4 as select 1 n"], "f4", COPIED),
        (&["select 1 n into f5"], "f5", COPIED),
        (&["create temp table t (n int)"], "t", COPIED),
        (&["select 1", "truncate f1"], "f1", COPIED),
    ] {
        ok(s, "begin");
        for sql in steps {
            ok(s, sql);
        }
        let sql = format!("copy {table} from stdin with (freeze)");
        let got = copied(s, &sql, "1");
        assert_eq!(got.as_deref().map_err(String::as_str), want, "{steps:?}");
        ok(s, "rollback");
    }
    ok(s, "begin isolation level repeatable read");
    ok(s, "select 1");
    ok(s, "truncate f1");
    assert_copy(s, into_f1, COPIED);
    ok(s, "rollback");
    assert_copy(s, "copy f1 from stdin with (freeze false)", COPIED);
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn freeze_refuses_a_partitioned_table_an_open_cursor_and_copy_to() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let s = &mut s;
    for sql in [
        "create table f1 (n int)",
        "create table p (n int) partition by range (n)",
        "create table p1 partition of p for values from (0) to (100)",
    ] {
        ok(s, sql);
    }
    let partitioned = Err("0A000 cannot perform COPY FREEZE on a partitioned table");
    assert_copy(s, "copy p from stdin with (freeze)", partitioned);
    ok(s, "begin");
    ok(s, "truncate p");
    assert_copy(s, "copy p from stdin with (freeze)", partitioned);
    ok(s, "rollback");
    ok(s, "begin");
    ok(s, "truncate p1");
    assert_copy(s, "copy p1 from stdin with (freeze)", COPIED);
    ok(s, "commit");
    ok(s, "begin");
    ok(
        s,
        "create table p2 partition of p for values from (100) to (200)",
    );
    assert_eq!(
        copied(s, "copy p2 from stdin with (freeze)", "150").as_deref(),
        Ok("COPY 1")
    );
    ok(s, "rollback");
    let busy = Err("25000 cannot perform COPY FREEZE because of prior transaction activity");
    let into_f1 = "copy f1 from stdin with (freeze)";
    for sql in ["begin", "declare c cursor for select 1", "truncate f1"] {
        ok(s, sql);
    }
    assert_copy(s, into_f1, busy);
    ok(s, "rollback");
    for sql in [
        "begin",
        "declare c cursor for select 1",
        "close c",
        "truncate f1",
    ] {
        ok(s, sql);
    }
    assert_copy(s, into_f1, COPIED);
    ok(s, "commit");
    // a held cursor outlives its transaction, and still counts
    for sql in [
        "begin",
        "declare c cursor with hold for select 1",
        "commit",
        "begin",
        "truncate f1",
    ] {
        ok(s, sql);
    }
    assert_copy(s, into_f1, busy);
    ok(s, "rollback");
    ok(s, "close c");
    assert_eq!(
        err_detail(s, "copy f1 to stdout with (freeze)").0,
        "22023 COPY FREEZE cannot be used with COPY TO"
    );
    // a value that is no Boolean is refused before the copy starts, and
    // with no position, as PostgreSQL refuses it
    for (sql, want) in [
        (
            "copy f1 from stdin with (freeze xyz)",
            "freeze requires a Boolean value",
        ),
        (
            "copy f1 from stdin with (freeze 2)",
            "freeze requires a Boolean value",
        ),
        (
            "copy f1 from stdin with (header 2)",
            "header requires a Boolean value or \"match\"",
        ),
    ] {
        send_query(s, sql);
        let (ty, body) = msg(s);
        assert_eq!(ty, b'E', "{sql}");
        let f = fields(&body);
        assert_eq!(
            (f[&b'C'].as_str(), f[&b'M'].as_str()),
            ("42601", want),
            "{sql}"
        );
        assert!(!f.contains_key(&b'P'), "{sql}: {f:?}");
        while msg(s).0 != b'Z' {}
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn freeze_from_a_file_is_refused_the_same_way() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let s = &mut s;
    let path = dir.join("rows.txt");
    std::fs::write(&path, "7\n").unwrap();
    let sql = format!("copy f1 from '{}' with (freeze)", path.display());
    ok(s, "create table f1 (n int)");
    assert_eq!(err_detail(s, &sql).0, NOT_NEW);
    ok(s, "begin");
    assert_eq!(err_detail(s, &sql).0, NOT_NEW);
    assert!(q(s, "select 1").unwrap_err().starts_with("25P02"));
    ok(s, "rollback");
    ok(s, "begin");
    ok(s, "truncate f1");
    ok(s, &sql);
    ok(s, "commit");
    assert_eq!(ok(s, "select n from f1"), ["7"]);
    child.kill().unwrap();
    child.wait().unwrap();
}
