//! One statement over the text protocol and as a prepared statement: its
//! rows (text values, or each binary row as hex) or its error, followed by
//! what SHOW WARNINGS then lists, so an expectation can be copied from a
//! MySQL reading.

use std::fmt::Write as _;
use std::net::TcpStream;

use crate::e2e_mysqlwire_query::{
    err_parts, is_result_eof, query_rows, read_columns_eof, read_packet, read_rows, send_query,
    write_packet,
};

pub(crate) type Rows = Vec<Vec<Option<String>>>;

/// The answer to one statement: rows or `(errno, SQLSTATE, message)`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Text(Rows),
    Binary(Vec<String>),
    Error(u16, String, String),
}

pub(crate) fn text(s: &mut TcpStream, sql: &str) -> Answer {
    send_query(s, sql);
    let (_, first) = read_packet(s);
    if first[0] == 0xff {
        let (errno, state, msg) = err_parts(&first);
        return Answer::Error(errno, state, msg);
    }
    Answer::Text(read_rows(s, &first))
}

pub(crate) fn prepared(s: &mut TcpStream, sql: &str) -> Answer {
    let mut prepare = vec![0x16];
    prepare.extend_from_slice(sql.as_bytes());
    write_packet(s, 0, &prepare);
    let (_, ok) = read_packet(s);
    if ok[0] == 0xff {
        let (errno, state, msg) = err_parts(&ok);
        return Answer::Error(errno, state, msg);
    }
    let columns = u16::from_le_bytes([ok[5], ok[6]]);
    assert_eq!(u16::from_le_bytes([ok[7], ok[8]]), 0, "{sql}");
    for _ in 0..columns {
        read_packet(s);
    }
    if columns > 0 {
        read_columns_eof(s);
    }
    let mut execute = vec![0x17];
    execute.extend_from_slice(&ok[1..5]);
    execute.extend_from_slice(&[0, 1, 0, 0, 0]);
    write_packet(s, 0, &execute);
    let (_, first) = read_packet(s);
    let answer = if first[0] == 0xff {
        let (errno, state, msg) = err_parts(&first);
        Answer::Error(errno, state, msg)
    } else {
        for _ in 0..columns {
            read_packet(s);
        }
        read_columns_eof(s);
        let mut rows = Vec::new();
        loop {
            let (_, row) = read_packet(s);
            if is_result_eof(&row) {
                break;
            }
            rows.push(row.iter().fold(String::new(), |mut out, b| {
                write!(out, "{b:02x}").unwrap();
                out
            }));
        }
        Answer::Binary(rows)
    };
    let mut close = vec![0x19];
    close.extend_from_slice(&ok[1..5]);
    write_packet(s, 0, &close);
    answer
}

/// SHOW WARNINGS as `(level, code, message)`.
pub(crate) fn warnings(s: &mut TcpStream) -> Vec<(String, String, String)> {
    (query_rows(s, "SHOW WARNINGS").into_iter())
        .map(|r| {
            let mut it = r.into_iter().map(Option::unwrap);
            (it.next().unwrap(), it.next().unwrap(), it.next().unwrap())
        })
        .collect()
}

/// A 1292 warning for each string read as a number.
pub(crate) fn truncated(values: &[&str]) -> Vec<(String, String, String)> {
    (values.iter())
        .map(|v| {
            let msg = format!("Truncated incorrect DOUBLE value: '{v}'");
            ("Warning".to_owned(), "1292".to_owned(), msg)
        })
        .collect()
}

/// Text rows from `|`-separated values, `N` for NULL, one row per entry.
pub(crate) fn rows(values: &[&str]) -> Rows {
    (values.iter())
        .map(|r| {
            (r.split('|'))
                .map(|v| (v != "N").then(|| v.to_owned()))
                .collect()
        })
        .collect()
}

/// Runs `sql` both ways and checks each answer and the warnings after it.
pub(crate) fn check(
    s: &mut TcpStream,
    sql: &str,
    text_want: &Answer,
    binary_want: &Answer,
    warned: &[(String, String, String)],
) {
    assert_eq!(&text(s, sql), text_want, "{sql}");
    assert_eq!(warnings(s), warned, "{sql}");
    assert_eq!(&prepared(s, sql), binary_want, "{sql}");
    assert_eq!(warnings(s), warned, "{sql} (prepared)");
}
