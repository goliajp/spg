//! MySQL's INSTR, LOCATE and POSITION search by the collation of the string
//! searched alone: a binary string sought in a character string is read as
//! its characters and found without regard to case, and a binary string
//! searched is matched byte for byte, its position counted in bytes; a
//! `COLLATE` on the string sought, or a column's collation there, changes
//! nothing. SPG took a binary or case-sensitive operand on either side as
//! a case-sensitive search and answered `instr('Bb', BINARY 'b')` and
//! `instr('Bb', 'b' COLLATE utf8mb4_bin)` with 2 where MySQL answers 1, and
//! described POSITION as a BIGINT of 20 digits where MySQL gives it the 11
//! of INSTR.

use super::both::{Answer, prepared, rows, text};
use crate::e2e_mysqlwire_query::{
    auth_open_mode_with_db, exec_ok, is_result_eof, read_columns_eof, read_packet, send_query,
    spawn,
};

fn bigint(v: u8) -> String {
    format!("0000{v:02x}00000000000000")
}

#[test]
fn mysql_searches_by_the_collation_of_the_string_searched() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "binary_search");
    exec_ok(
        &mut s,
        "CREATE TABLE t (cb varchar(9) COLLATE utf8mb4_bin, \
         ci varchar(9) COLLATE utf8mb4_0900_ai_ci, hb varchar(9) COLLATE utf8mb4_bin, \
         hi varchar(9) COLLATE utf8mb4_0900_ai_ci)",
    );
    exec_ok(&mut s, "INSERT INTO t VALUES ('b', 'b', 'Bb', 'Bb')");
    // measured on MySQL 9.7.4, both protocols
    let cases = [
        ("SELECT instr('Bb', 'b' COLLATE utf8mb4_bin)", 1),
        ("SELECT instr('Bb' COLLATE utf8mb4_bin, 'b')", 2),
        ("SELECT locate('b' COLLATE utf8mb4_bin, 'Bb')", 1),
        ("SELECT locate('b', 'Bb' COLLATE utf8mb4_bin)", 2),
        ("SELECT position('b' COLLATE utf8mb4_bin IN 'Bb')", 1),
        ("SELECT position('b' IN 'Bb' COLLATE utf8mb4_bin)", 2),
        ("SELECT locate('b' COLLATE utf8mb4_bin, 'Bb', 1)", 1),
        (
            "SELECT instr('Bb' COLLATE utf8mb4_0900_ai_ci, 'b' COLLATE utf8mb4_bin)",
            1,
        ),
        ("SELECT instr('Bb', BINARY 'b')", 1),
        ("SELECT instr('Bb', x'62')", 1),
        ("SELECT instr('Bb', _binary 'b')", 1),
        ("SELECT instr('Bb', CAST('b' AS BINARY))", 1),
        ("SELECT instr(BINARY 'Bb', 'b')", 2),
        ("SELECT instr(_binary 'Bb', 'b')", 2),
        ("SELECT locate(BINARY 'b', 'Bb')", 1),
        ("SELECT locate('b', BINARY 'Bb')", 2),
        ("SELECT position(BINARY 'b' IN 'Bb')", 1),
        ("SELECT position('b' IN BINARY 'Bb')", 2),
        ("SELECT instr('Bb', cb) FROM t", 1),
        ("SELECT instr('Bb', ci) FROM t", 1),
        ("SELECT locate(cb, 'Bb') FROM t", 1),
        ("SELECT position(cb IN 'Bb') FROM t", 1),
        ("SELECT instr(hi, cb) FROM t", 1),
        ("SELECT instr(hb, ci) FROM t", 2),
        ("SELECT instr(hi, 'b' COLLATE utf8mb4_bin) FROM t", 1),
        ("SELECT instr(hb, 'b') FROM t", 2),
        ("SELECT instr(hb, 'B') FROM t", 1),
        ("SELECT instr(hb, BINARY 'b') FROM t", 2),
        ("SELECT instr(hi, BINARY 'b') FROM t", 1),
        ("SELECT instr('Ää', BINARY 'ä')", 1),
        ("SELECT instr(BINARY 'Ää', 'ä')", 3),
        ("SELECT locate(BINARY 'ä', 'xÄä')", 2),
    ];
    for (sql, want) in cases {
        let shown = want.to_string();
        assert_eq!(text(&mut s, sql), Answer::Text(rows(&[&shown])), "{sql}");
        let row = Answer::Binary(vec![bigint(want)]);
        assert_eq!(prepared(&mut s, sql), row, "{sql} (prepared)");
    }
    for sql in ["SELECT position('b' IN 'Bb')", "SELECT instr('Bb', 'b')"] {
        assert_eq!(display_width(&mut s, sql), 11, "{sql}");
    }
}

/// The display width of the one column `sql` returns.
fn display_width(s: &mut std::net::TcpStream, sql: &str) -> u32 {
    send_query(s, sql);
    read_packet(s);
    let (_, def) = read_packet(s);
    read_columns_eof(s);
    while !is_result_eof(&read_packet(s).1) {}
    // after six length-prefixed strings: the 0x0c marker, charset (2), length (4)
    let mut at = 0;
    for _ in 0..6 {
        at += 1 + usize::from(def[at]);
    }
    u32::from_le_bytes(def[at + 3..at + 7].try_into().unwrap())
}
