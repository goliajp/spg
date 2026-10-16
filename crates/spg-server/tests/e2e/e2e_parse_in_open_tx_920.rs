//! 9.2.0 — Parse and Describe inside a transaction see what it made.
//!
//! Over the extended protocol, which every driver uses, a statement naming
//! a table created earlier in the same transaction failed at Parse with
//! `relation "t" does not exist`: Parse checked it against the committed
//! catalog. PostgreSQL 18.6 answers the row.

use crate::common;
use crate::e2e_pg_extended::{
    cells, local_spawn, open, read_message, read_until_ready, send_bind_binary_results,
    send_bind_text, send_execute, send_msg, send_parse, send_query, send_sync, unique_tmpdir,
};

#[test]
fn a_table_made_in_the_open_transaction_is_parsed_described_and_read() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "BEGIN",
        "CREATE TABLE t (a int, b text)",
        "INSERT INTO t VALUES (7, 'x')",
    ] {
        send_query(&mut s, sql);
        for m in read_until_ready(&mut s) {
            assert_ne!(m.ty, b'E', "{}", String::from_utf8_lossy(&m.body));
        }
    }
    send_parse(&mut s, "p", "SELECT a, b FROM t");
    send_msg(&mut s, b'D', b"Sp\0");
    send_bind_binary_results(&mut s, "pp", "p");
    send_msg(&mut s, b'D', b"Ppp\0");
    send_execute(&mut s, "pp");
    send_sync(&mut s);
    // the statement's Describe and the portal's
    let (described, rows) = answers(&mut s);
    assert_eq!(described, 2);
    assert_eq!(
        rows,
        [[Some(7i32.to_be_bytes().to_vec()), Some(b"x".to_vec())]]
    );

    // a portal described with nothing executed after it
    send_bind_text(&mut s, "pq", "p", &[]);
    send_msg(&mut s, b'D', b"Ppq\0");
    send_sync(&mut s);
    assert_eq!(answers(&mut s), (1, Vec::new()));

    // and one read in the text format
    send_bind_text(&mut s, "pt", "p", &[]);
    send_msg(&mut s, b'D', b"Ppt\0");
    send_execute(&mut s, "pt");
    send_sync(&mut s);
    let (described, rows) = answers(&mut s);
    assert_eq!(described, 1);
    assert_eq!(rows, [[Some(b"7".to_vec()), Some(b"x".to_vec())]]);
}

/// The RowDescriptions (each of two columns) and rows up to ReadyForQuery,
/// which must find the transaction still open.
fn answers(s: &mut std::net::TcpStream) -> (usize, Vec<Vec<Option<Vec<u8>>>>) {
    let mut rows = Vec::new();
    let mut described = 0;
    loop {
        let m = read_message(s);
        match m.ty {
            b'E' => panic!("{}", String::from_utf8_lossy(&m.body)),
            b'T' => {
                assert_eq!(u16::from_be_bytes([m.body[0], m.body[1]]), 2);
                described += 1;
            }
            b'D' => rows.push(cells(&m.body)),
            b'Z' => {
                assert_eq!(m.body, b"T");
                return (described, rows);
            }
            _ => {}
        }
    }
}
