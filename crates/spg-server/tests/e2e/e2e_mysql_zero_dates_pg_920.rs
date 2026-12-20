//! 9.2.0 — MySQL's all-zero date and time is no PostgreSQL date: a
//! PostgreSQL client that reads one gets 22008 naming the column, through
//! every way a row goes out, and its connection goes on.

use std::net::TcpStream;

use crate::common;
use crate::e2e_error_position_900::{field, query, read_until_ready, send_msg};
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok, query_rows};
use crate::e2e_table_locks_920::{connect, ok, q, unique_dir};

pub(crate) const DATE: &str =
    "22008 MySQL zero date '0000-00-00' in column \"d\" cannot be represented as date";
const DATETIME: &str = "22008 MySQL zero datetime '0000-00-00 00:00:00' in column \"dt\" \
     cannot be represented as timestamp without time zone";
const STAMP: &str = "22008 MySQL zero datetime '0000-00-00 00:00:00' in column \"ts\" \
     cannot be represented as timestamp without time zone";

/// Row 1 is ordinary, row 2 all zeros, row 3 the epoch.
pub(crate) fn server(dir: &std::path::Path) -> (common::ChildGuard, TcpStream, TcpStream) {
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_pgwire()
        .with_mysqlwire()
        .spawn();
    let mut my = auth_open_mode_with_db(&addrs.mysqlwire.expect("mysql"), "postgres");
    for sql in [
        "CREATE TABLE z (id int PRIMARY KEY, d date NOT NULL, dt datetime(3) NOT NULL, \
         ts timestamp NOT NULL, n date)",
        "INSERT INTO z VALUES (1, '2020-01-02', '2020-01-02 03:04:05.125', '2020-01-02 03:04:05', NULL), \
         (2, '2020-01-02', '2020-01-02 03:04:05.125', '2020-01-02 03:04:05', NULL), \
         (3, '1970-01-01', '1970-01-01 00:00:00', '1970-01-02 00:00:00', '1970-01-01')",
        "SET sql_mode = ''",
        "UPDATE z SET d = NULL, dt = NULL, ts = NULL WHERE id = 2",
    ] {
        exec_ok(&mut my, sql);
    }
    (
        common::ChildGuard(child),
        my,
        connect(&addrs.pgwire.expect("pg")),
    )
}

/// One extended query: the cells of its rows (hex in the binary format),
/// its error, and whether a CommandComplete came.
pub(crate) fn extended(
    s: &mut TcpStream,
    sql: &str,
    formats: &[u16],
    max_rows: u32,
) -> (usize, Option<String>, bool) {
    let mut parse = format!("\0{sql}\0").into_bytes();
    parse.extend_from_slice(&0u16.to_be_bytes());
    send_msg(s, b'P', &parse);
    let mut bind = b"\0\0\0\0\0\0".to_vec();
    bind.extend_from_slice(&u16::try_from(formats.len()).unwrap().to_be_bytes());
    for f in formats {
        bind.extend_from_slice(&f.to_be_bytes());
    }
    send_msg(s, b'B', &bind);
    let mut execute = b"\0".to_vec();
    execute.extend_from_slice(&max_rows.to_be_bytes());
    send_msg(s, b'E', &execute);
    if max_rows > 0 {
        send_msg(s, b'E', &[0, 0, 0, 0, 0]);
    }
    send_msg(s, b'S', &[]);
    outcome(&read_until_ready(s))
}

pub(crate) fn outcome(
    msgs: &[crate::e2e_error_position_900::PgMessage],
) -> (usize, Option<String>, bool) {
    let e = msgs.iter().find(|m| m.ty == b'E').map(|m| {
        let part = |c| field(&m.body, c).unwrap_or_default();
        format!("{} {}", part(b'C'), part(b'M'))
    });
    (
        msgs.iter().filter(|m| m.ty == b'D').count(),
        e,
        msgs.iter().any(|m| m.ty == b'C'),
    )
}

#[test]
fn a_zero_date_is_refused_in_every_result_format() {
    let dir = unique_dir();
    let (_guard, _my, mut pg) = server(&dir);
    for (col, want) in [("d", DATE), ("dt", DATETIME), ("ts", STAMP)] {
        for sql in [
            format!("SELECT {col} FROM z WHERE id = 2"),
            format!("SELECT id, {col} FROM z"),
            format!("SELECT {col} FROM z ORDER BY id"),
            format!("SELECT {col} FROM z WHERE id < 3 UNION ALL SELECT {col} FROM z WHERE id = 3"),
            format!("WITH w AS (SELECT * FROM z) SELECT {col} FROM w"),
        ] {
            let simple = outcome(&query(&mut pg, &sql));
            assert_eq!(simple.1.as_deref(), Some(want), "simple {sql}");
            assert!(!simple.2, "CommandComplete after the error: {sql}");
            for formats in [&[][..], &[1]] {
                for max_rows in [0, 1] {
                    let (_, e, done) = extended(&mut pg, &sql, formats, max_rows);
                    assert_eq!(e.as_deref(), Some(want), "{formats:?} {max_rows} {sql}");
                    assert!(!done, "{formats:?} {max_rows} {sql}");
                }
            }
        }
        // the first column in binary, the second in text, and the reverse
        for formats in [[1, 0], [0, 1]] {
            let sql = format!("SELECT id, {col} FROM z ORDER BY id");
            let (_, e, done) = extended(&mut pg, &sql, &formats, 0);
            assert_eq!((e.as_deref(), done), (Some(want), false), "{formats:?}");
        }
    }
    assert_eq!(ok(&mut pg, "SELECT 41 + 1"), ["42"]);
}

#[test]
fn rows_without_a_zero_date_are_read() {
    let dir = unique_dir();
    let (_guard, _my, mut pg) = server(&dir);
    assert_eq!(
        ok(&mut pg, "SELECT id, n FROM z ORDER BY id"),
        ["1|NULL", "2|NULL", "3|1970-01-01"]
    );
    let sql = "SELECT d, dt FROM z WHERE id <> 2 ORDER BY id";
    assert_eq!(
        ok(&mut pg, sql),
        [
            "2020-01-02|2020-01-02 03:04:05.125",
            "1970-01-01|1970-01-01 00:00:00"
        ]
    );
    assert_eq!(extended(&mut pg, sql, &[1], 0), (2, None, true));
    assert_eq!(ok(&mut pg, "SELECT count(d) FROM z"), ["3"]);
    ok(&mut pg, "CREATE TABLE i (d date, ts timestamp)");
    ok(
        &mut pg,
        "INSERT INTO i VALUES ('infinity', '-infinity'), ('-infinity', 'infinity')",
    );
    assert_eq!(
        ok(&mut pg, "SELECT d, ts FROM i ORDER BY d"),
        ["-infinity|infinity", "infinity|-infinity"]
    );
}

#[test]
fn a_record_and_a_cursor_holding_a_zero_date_are_refused() {
    let dir = unique_dir();
    let (_guard, _my, mut pg) = server(&dir);
    for sql in ["SELECT z FROM z", "SELECT array_agg(z) FROM z"] {
        let e = q(&mut pg, sql).expect_err(sql);
        assert!(e.starts_with("22008 MySQL zero date"), "{sql}: {e}");
    }
    let e = q(&mut pg, "SELECT row_to_json(z) FROM z").expect_err("row_to_json");
    assert!(e.starts_with("22008 MySQL zero date"), "{e}");
    // these rows are made at DECLARE, a plain scan's at FETCH
    for query in [
        "SELECT d FROM z ORDER BY id",
        "SELECT a.d FROM z a JOIN z b ON a.id = b.id ORDER BY a.id",
        "SELECT max(d) AS d FROM z GROUP BY id ORDER BY id",
    ] {
        ok(&mut pg, "BEGIN");
        ok(&mut pg, &format!("DECLARE c SCROLL CURSOR FOR {query}"));
        assert_eq!(ok(&mut pg, "FETCH 1 FROM c"), ["2020-01-02"], "{query}");
        ok(&mut pg, "MOVE 1 FROM c");
        assert_eq!(ok(&mut pg, "FETCH 1 FROM c"), ["1970-01-01"], "{query}");
        let back = q(&mut pg, "FETCH PRIOR FROM c").expect_err("FETCH");
        assert_eq!(back, DATE, "{query}");
        assert!(q(&mut pg, "SELECT 1").unwrap_err().starts_with("25P02"));
        ok(&mut pg, "ROLLBACK");
        assert_eq!(ok(&mut pg, "SELECT 1"), ["1"]);
    }
    ok(&mut pg, "BEGIN");
    ok(&mut pg, "DECLARE c CURSOR FOR SELECT d FROM z WHERE id < 3");
    assert_eq!(ok(&mut pg, "FETCH 1 FROM c"), ["2020-01-02"]);
    assert_eq!(q(&mut pg, "FETCH 1 FROM c").expect_err("FETCH"), DATE);
    ok(&mut pg, "ROLLBACK");
    ok(
        &mut pg,
        "DECLARE h CURSOR WITH HOLD FOR SELECT d FROM z ORDER BY id",
    );
    assert_eq!(ok(&mut pg, "FETCH 1 FROM h"), ["2020-01-02"]);
    assert_eq!(q(&mut pg, "FETCH ALL FROM h").expect_err("FETCH"), DATE);
}

#[test]
fn a_column_with_a_time_zone_is_named_so() {
    let dir = unique_dir();
    let (_guard, mut my, mut pg) = server(&dir);
    ok(&mut pg, "CREATE TABLE tz (id int, t timestamptz)");
    exec_ok(&mut my, "INSERT INTO tz VALUES (1, 0)");
    let want = "22008 MySQL zero datetime '0000-00-00 00:00:00' in column \"t\" cannot be \
                represented as timestamp with time zone";
    assert_eq!(q(&mut pg, "SELECT t FROM tz").expect_err("t"), want);
    for formats in [&[][..], &[1]] {
        let (_, e, _) = extended(&mut pg, "SELECT t FROM tz", formats, 0);
        assert_eq!(e.as_deref(), Some(want), "{formats:?}");
    }
}

#[test]
fn a_rule_s_rows_are_refused() {
    let dir = unique_dir();
    let (_guard, _my, mut pg) = server(&dir);
    ok(&mut pg, "CREATE TABLE r (id int)");
    ok(
        &mut pg,
        "CREATE RULE told AS ON INSERT TO r DO ALSO SELECT d FROM z WHERE id = NEW.id",
    );
    let e = q(&mut pg, "INSERT INTO r VALUES (2)").expect_err("a zero date");
    assert_eq!(e, DATE);
    ok(&mut pg, "INSERT INTO r VALUES (1)");
    assert_eq!(ok(&mut pg, "SELECT id FROM r"), ["1"]);
}

/// A statement whose RETURNING cannot be told does not happen.
#[test]
fn returning_a_zero_date_takes_the_write_back() {
    let dir = unique_dir();
    let (_guard, mut my, mut pg) = server(&dir);
    for sql in [
        "UPDATE z SET id = id + 10 RETURNING d",
        "DELETE FROM z RETURNING d",
        "INSERT INTO z SELECT id + 20, d, dt, ts, n FROM z RETURNING d",
    ] {
        assert_eq!(q(&mut pg, sql).expect_err(sql), DATE);
        let (_, e, done) = extended(&mut pg, sql, &[1], 0);
        assert_eq!((e.as_deref(), done), (Some(DATE), false), "{sql}");
        assert_eq!(ok(&mut pg, "SELECT id FROM z ORDER BY id"), ["1", "2", "3"]);
    }
    for sql in [
        "UPDATE z SET id = id + 10 RETURNING z",
        "UPDATE z SET id = id + 10 WHERE id = 2 RETURNING ARRAY[z]",
    ] {
        let e = q(&mut pg, sql).expect_err(sql);
        assert!(e.starts_with("22008 MySQL zero date"), "{sql}: {e}");
        assert_eq!(ok(&mut pg, "SELECT id FROM z ORDER BY id"), ["1", "2", "3"]);
    }
    // a write that tells nothing of it goes through, and keeps it
    ok(
        &mut pg,
        "INSERT INTO z SELECT 4, d, dt, ts, n FROM z WHERE id = 2 RETURNING id",
    );
    let rows = query_rows(&mut my, "SELECT d, dt, ts FROM z WHERE id = 4");
    let want = [
        "0000-00-00",
        "0000-00-00 00:00:00.000",
        "0000-00-00 00:00:00",
    ];
    assert_eq!(rows, [want.map(|s| Some(s.to_string())).to_vec()]);
}

#[test]
fn copy_out_refuses_a_zero_date() {
    let dir = unique_dir();
    let (_guard, _my, mut pg) = server(&dir);
    let file = dir.join("z.out");
    let file = file.display();
    for sql in [
        "COPY z (id, d) TO STDOUT".to_string(),
        "COPY (SELECT id, d FROM z ORDER BY id) TO STDOUT".to_string(),
        "COPY (SELECT d FROM z) TO STDOUT WITH (FORMAT csv, HEADER)".to_string(),
        format!("COPY z (id, d) TO '{file}'"),
        format!("COPY (SELECT d FROM z) TO '{file}'"),
    ] {
        let (_, e, done) = outcome(&query(&mut pg, &sql));
        assert_eq!((e.as_deref(), done), (Some(DATE), false), "{sql}");
    }
    let lines: Vec<String> = query(
        &mut pg,
        "COPY (SELECT id, d FROM z WHERE id <> 2) TO STDOUT",
    )
    .iter()
    .filter(|m| m.ty == b'd')
    .map(|m| String::from_utf8_lossy(&m.body).into_owned())
    .collect();
    assert_eq!(lines, ["1\t2020-01-02\n", "3\t1970-01-01\n"]);
    assert_eq!(ok(&mut pg, "SELECT 1"), ["1"]);
}
