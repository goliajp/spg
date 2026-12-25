//! A MySQL prepared SELECT that writes, through a function it calls,
//! is logged with its parameters' values: its record held the `?`, so what
//! it wrote was gone after a crash with the rest of its transaction.

use std::net::TcpStream;

use crate::common::wal_record_bytes;
use crate::e2e_bound_writing_selects_920::simple;
use crate::e2e_mysql_bound_limit_920::{open, query, read_packet, write_packet};
use crate::e2e_table_locks_920::unique_dir;
use crate::e2e_wal_quarantine_visible_920::{start_logged, startup_line};

/// PREPARE `sql` and EXECUTE it with one INT parameter; how many rows it
/// answered, or the error.
fn prepared(s: &mut TcpStream, sql: &str, value: i32) -> Result<usize, String> {
    prepared_as(s, sql, 0x03, &value.to_le_bytes())
}

/// The same with a parameter of type `kind`, its value as the wire has it.
fn prepared_as(s: &mut TcpStream, sql: &str, kind: u8, value: &[u8]) -> Result<usize, String> {
    let refused =
        |p: &[u8]| (p[0] == 0xff).then(|| format!("{sql}: {}", String::from_utf8_lossy(&p[3..])));
    let mut p = vec![0x16];
    p.extend_from_slice(sql.as_bytes());
    write_packet(s, 0, &p);
    let ok = read_packet(s);
    if let Some(e) = refused(&ok) {
        return Err(e);
    }
    let ncols = u16::from_le_bytes(ok[5..7].try_into().unwrap());
    let nparams = u16::from_le_bytes(ok[7..9].try_into().unwrap());
    assert_eq!(nparams, 1, "{sql}");
    let defs = |n: u16| if n == 0 { 0 } else { n + 1 };
    for _ in 0..defs(nparams) + defs(ncols) {
        read_packet(s);
    }
    let mut e = vec![0x17];
    e.extend_from_slice(&ok[1..5]);
    e.push(0);
    e.extend_from_slice(&1u32.to_le_bytes());
    e.extend_from_slice(&[0, 1, kind, 0]);
    e.extend_from_slice(value);
    write_packet(s, 0, &e);
    let first = read_packet(s);
    if let Some(e) = refused(&first) {
        return Err(e);
    }
    if first[0] == 0 {
        return Ok(0); // an OK packet: no rows
    }
    for _ in 0..=first[0] {
        read_packet(s);
    }
    let mut rows = 0;
    loop {
        let row = read_packet(s);
        if row[0] == 0xfe && row.len() < 9 {
            return Ok(rows);
        }
        if let Some(e) = refused(&row) {
            return Err(e);
        }
        rows += 1;
    }
}

const SETUP: &[&str] = &[
    "CREATE TABLE t# (id int, v int)",
    "INSERT INTO t# VALUES (1, 10), (2, 20)",
    "CREATE TABLE k# (a int, \"b c\" text)",
    "CREATE SEQUENCE s#",
    "CREATE FUNCTION f#(x int) RETURNS int LANGUAGE plpgsql AS \
     $$ BEGIN INSERT INTO k# VALUES (x, 'q'); RETURN x; END $$",
];

const STATE: &str = "SELECT (SELECT string_agg(id || ':' || v, ' ' ORDER BY id) FROM t#), \
     (SELECT string_agg(a::text, ' ' ORDER BY a) FROM k#), last_value, is_called FROM s#";

const CASES: &[(&str, i32, &str)] = &[
    ("SELECT f#(?)", 7, "1:10 2:20|7|1|f"),
    ("SELECT f#(?) AS `b c`", 7, "1:10 2:20|7|1|f"),
    (
        "SELECT v FROM t# WHERE f#(?) > 0 AND id = 1",
        6,
        "1:10 2:20|6|1|f",
    ),
    ("SELECT setval('s#', ?)", 50, "1:10 2:20|NULL|50|t"),
    ("SELECT nextval('s#') + ?", 1, "1:10 2:20|NULL|1|t"),
    (
        "SELECT v, 'nextval(' FROM t# WHERE id = ?",
        1,
        "1:10 2:20|NULL|1|f",
    ),
];

#[test]
fn a_mysql_prepared_select_that_writes_is_there_after_a_crash() {
    let dir = unique_dir();
    let (guard, pg, my) = start_logged(&dir, &dir.join("start-1.log"), &[]);
    let mut s = crate::e2e_pg_extended::open(&pg);
    let mut m = open(&my);
    simple(&mut s, "CREATE TABLE beside (n int)");
    let mut wrong = Vec::new();
    let mut want = Vec::new();
    for (i, (sql, value, left)) in CASES.iter().enumerate() {
        for block in [false, true] {
            let n = (2 * i + usize::from(block)).to_string();
            for q in SETUP {
                simple(&mut s, &q.replace('#', &n));
            }
            let sql = sql.replace('#', &n);
            if block {
                query(&mut m, "BEGIN");
                query(&mut m, &format!("INSERT INTO beside VALUES ({n})"));
            }
            if let Err(e) = prepared(&mut m, &sql, *value) {
                wrong.push(format!("block={block} {e}"));
            }
            if block {
                query(&mut m, "COMMIT");
            }
            want.push((STATE.replace('#', &n), *left, sql, block, n));
        }
    }
    let mut check = |s: &mut TcpStream, when: &str| {
        for (state, want, sql, block, n) in &want {
            let got = simple(s, state);
            if got != [*want] {
                wrong.push(format!(
                    "{when}: {sql} block={block} left {got:?}, not {want}"
                ));
            }
            let beside = simple(s, &format!("SELECT count(*) FROM beside WHERE n = {n}"));
            if *block && beside != ["1"] {
                wrong.push(format!("{when}: {sql} took the INSERT beside it along"));
            }
        }
    };
    check(&mut s, "live");
    drop((s, m, guard));
    let log = dir.join("start-2.log");
    let (_guard, pg, _) = start_logged(&dir, &log, &[]);
    let mut s = crate::e2e_pg_extended::open(&pg);
    check(&mut s, "after a crash");
    let line = startup_line(&log);
    if !line.contains("quarantined 0 ") {
        wrong.push(line);
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_mysql_prepared_read_writes_no_record() {
    let dir = unique_dir();
    let (_guard, pg, my) = start_logged(&dir, &dir.join("start-1.log"), &[]);
    let mut s = crate::e2e_pg_extended::open(&pg);
    let mut m = open(&my);
    for q in SETUP {
        simple(&mut s, &q.replace('#', ""));
    }
    let bytes = || wal_record_bytes(&dir.join("d.wal"));
    let before = bytes();
    assert_eq!(prepared(&mut m, "SELECT v FROM t WHERE id >= ?", 1), Ok(2));
    assert_eq!(bytes(), before, "a read was logged");
    // a block of this isolation level logs its two ends whatever it reads,
    // the session's first one its settings too
    let mut block = |read: bool| {
        let start = bytes();
        query(&mut m, "BEGIN");
        if read {
            assert_eq!(prepared(&mut m, "SELECT v FROM t WHERE id >= ?", 1), Ok(2));
        }
        query(&mut m, "COMMIT");
        bytes() - start
    };
    block(false);
    let empty = block(false);
    assert_eq!(block(true), empty, "a read in a block was logged");
    let before = bytes();
    prepared(&mut m, "SELECT f(?)", 1).unwrap();
    assert!(bytes() > before, "the log's length shows a write");
}

/// A function that draws from a sequence, directly after a call that writes,
/// is there after a crash.
#[test]
fn what_follows_a_mysql_writing_call_is_there_after_a_crash() {
    let dir = unique_dir();
    let (guard, pg, my) = start_logged(&dir, &dir.join("start-1.log"), &[]);
    let mut s = crate::e2e_pg_extended::open(&pg);
    let mut m = open(&my);
    let draws = "CREATE FUNCTION dr#() RETURNS bigint LANGUAGE sql AS $$ SELECT nextval('s#') $$";
    for block in [false, true] {
        let n = usize::from(block).to_string();
        for q in SETUP.iter().chain(&[draws]) {
            simple(&mut s, &q.replace('#', &n));
        }
        if block {
            query(&mut m, "BEGIN");
        }
        prepared(&mut m, &format!("SELECT f{n}(?)"), 7).unwrap();
        assert_eq!(
            prepared(&mut m, &format!("SELECT dr{n}() + ?"), 0),
            Ok(1),
            "block={block}"
        );
        if block {
            query(&mut m, "COMMIT");
        }
    }
    let mut wrong = Vec::new();
    let mut check = |s: &mut TcpStream, when: &str| {
        for n in ["0", "1"] {
            let got = simple(s, &STATE.replace('#', n));
            if got != ["1:10 2:20|7|1|t"] {
                wrong.push(format!("{when}: case {n} left {got:?}"));
            }
        }
    };
    check(&mut s, "live");
    drop((s, m, guard));
    let (_guard, pg, _) = start_logged(&dir, &dir.join("start-2.log"), &[]);
    check(&mut crate::e2e_pg_extended::open(&pg), "after a crash");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A string keeps its quotes, backslashes and control characters in the
/// log, in either reading of a backslash.
#[test]
fn a_mysql_bound_string_is_logged_as_it_was_sent() {
    let dir = unique_dir();
    let (guard, pg, my) = start_logged(&dir, &dir.join("start-1.log"), &[]);
    let mut s = crate::e2e_pg_extended::open(&pg);
    simple(&mut s, "CREATE TABLE w (n int, v text)");
    simple(
        &mut s,
        "CREATE FUNCTION f(n int, x text) RETURNS int LANGUAGE plpgsql AS \
         $$ BEGIN INSERT INTO w VALUES (n, x); RETURN n; END $$",
    );
    let texts: [&[u8]; 6] = [
        b"it's \"q\" \\ `b` ? $1",
        b"\\n\\\\x\\%",
        b"\\'",
        b"\\",
        b"\0\"\\",
        b"a\n\tb",
    ];
    let mut n = 0;
    for mode in ["", "NO_BACKSLASH_ESCAPES"] {
        let mut m = open(&my);
        query(&mut m, &format!("SET sql_mode = '{mode}'"));
        for text in texts {
            for (before, sql) in [
                ("", "SELECT f(#, ?)"),
                // the DDL has the block logged as its statements
                (
                    "CREATE TEMPORARY TABLE x# (a int)",
                    "INSERT INTO w VALUES (#, ?)",
                ),
            ] {
                n += 1;
                query(&mut m, "BEGIN");
                if !before.is_empty() {
                    query(&mut m, &before.replace('#', &n.to_string()));
                }
                let value = [&[u8::try_from(text.len()).unwrap()], text].concat();
                prepared_as(&mut m, &sql.replace('#', &n.to_string()), 0xfd, &value).unwrap();
                query(&mut m, "COMMIT");
            }
        }
    }
    let state = "SELECT n, encode(convert_to(v, 'UTF8'), 'hex') FROM w ORDER BY n";
    let live = simple(&mut s, state);
    assert_eq!(live.len(), 24);
    drop((s, guard));
    let (_guard, pg, _) = start_logged(&dir, &dir.join("start-2.log"), &[]);
    let after = simple(&mut crate::e2e_pg_extended::open(&pg), state);
    assert_eq!(after, live);
}
