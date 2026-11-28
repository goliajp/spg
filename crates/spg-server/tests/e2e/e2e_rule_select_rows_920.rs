//! 9.2.0 — a rule's SELECT returns its rows to the client, ahead of the
//! statement's own result, as PostgreSQL 18.6 does in the simple query
//! protocol: one result per rule command over every affected row, an empty
//! one when no row was affected, the columns of a bare NEW or OLD named for
//! theirs, a rule fired by another rule's command included. An INSTEAD rule's statement reports the count of the rule's last
//! command of its own kind. A rule fired by a body's statement, and any rule
//! under the extended protocol, returns nothing. An UPDATE or DELETE that
//! names neither NEW nor OLD changes each of its rows once. SPG sent none of
//! these rows, ran such a command once per affected row (`p = p + 10` twice),
//! and an INSTEAD rule's statement reported its source row count.

use std::io::{Read, Write};
use std::net::TcpStream;

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

fn msg(s: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut h = [0u8; 5];
    s.read_exact(&mut h).unwrap();
    let len = u32::from_be_bytes([h[1], h[2], h[3], h[4]]) as usize;
    let mut body = vec![0u8; len - 4];
    s.read_exact(&mut body).unwrap();
    (h[0], body)
}

fn send(s: &mut TcpStream, ty: u8, body: &[u8]) {
    let mut out = vec![ty];
    out.extend_from_slice(&((body.len() + 4) as u32).to_be_bytes());
    out.extend_from_slice(body);
    s.write_all(&out).unwrap();
}

fn cstr(b: &[u8], at: &mut usize) -> String {
    let end = *at + b[*at..].iter().position(|&c| c == 0).unwrap();
    let s = String::from_utf8_lossy(&b[*at..end]).into_owned();
    *at = end + 1;
    s
}

/// The messages up to ReadyForQuery, one line each: `T name:oid …`,
/// `D cell|cell`, `C tag`, `E sqlstate`.
fn transcript(s: &mut TcpStream) -> String {
    let mut out = Vec::new();
    loop {
        let (ty, b) = msg(s);
        match ty {
            b'T' => {
                let n = u16::from_be_bytes([b[0], b[1]]);
                let mut at = 2;
                let cols: Vec<String> = (0..n)
                    .map(|_| {
                        let name = cstr(&b, &mut at);
                        let oid = u32::from_be_bytes(b[at + 6..at + 10].try_into().unwrap());
                        at += 18;
                        format!("{name}:{oid}")
                    })
                    .collect();
                out.push(format!("T {}", cols.join(" ")));
            }
            b'D' => {
                let n = u16::from_be_bytes([b[0], b[1]]);
                let mut at = 2;
                let cells: Vec<String> = (0..n)
                    .map(|_| {
                        let len = i32::from_be_bytes(b[at..at + 4].try_into().unwrap());
                        at += 4;
                        if len < 0 {
                            return String::from("NULL");
                        }
                        let v = String::from_utf8_lossy(&b[at..at + len as usize]).into_owned();
                        at += len as usize;
                        v
                    })
                    .collect();
                out.push(format!("D {}", cells.join("|")));
            }
            b'C' => out.push(format!("C {}", cstr(&b, &mut 0))),
            b'E' => {
                let code = b
                    .split(|&c| c == 0)
                    .find(|f| f.first() == Some(&b'C'))
                    .unwrap();
                out.push(format!("E {}", String::from_utf8_lossy(&code[1..])));
            }
            b'Z' => return out.join("\n"),
            _ => {}
        }
    }
}

pub(crate) fn simple(s: &mut TcpStream, sql: &str) -> String {
    send(s, b'Q', format!("{sql}\0").as_bytes());
    transcript(s)
}

/// `sql` through Parse, Bind, Execute and Sync, its one parameter `arg`.
fn extended(s: &mut TcpStream, sql: &str, arg: &str) -> String {
    send(s, b'P', format!("\0{sql}\0\0\0").as_bytes());
    let mut bind = b"\0\0\0\0\0\x01".to_vec();
    bind.extend_from_slice(&(arg.len() as i32).to_be_bytes());
    bind.extend_from_slice(arg.as_bytes());
    bind.extend_from_slice(b"\0\0");
    send(s, b'B', &bind);
    send(s, b'E', b"\0\0\0\0\0");
    send(s, b'S', b"");
    transcript(s)
}

const CASES: [(&str, &str); 14] = [
    ("CREATE TABLE ra (a int, t text)", "C CREATE TABLE"),
    ("CREATE TABLE rb (b int)", "C CREATE TABLE"),
    ("INSERT INTO rb VALUES (7), (8)", "C INSERT 0 2"),
    (
        "CREATE RULE r1 AS ON INSERT TO ra DO ALSO SELECT new.a * 10 AS x, new.t",
        "C CREATE RULE",
    ),
    (
        "INSERT INTO ra VALUES (1, 'p'), (2, NULL)",
        "T x:23 t:25\nD 10|p\nD 20|NULL\nC SELECT 2\nC INSERT 0 2",
    ),
    (
        "INSERT INTO ra SELECT 9, 'z' WHERE false",
        "T x:23 t:25\nC SELECT 0\nC INSERT 0 0",
    ),
    (
        "CREATE RULE r2 AS ON INSERT TO ra DO ALSO SELECT b FROM rb WHERE b > 7",
        "C CREATE RULE",
    ),
    (
        "INSERT INTO ra VALUES (3, 'q')",
        "T x:23 t:25\nD 30|q\nC SELECT 1\nT b:23\nD 8\nC SELECT 1\nC INSERT 0 1",
    ),
    ("DO $$ BEGIN INSERT INTO ra VALUES (4, 'r'); END $$", "C DO"),
    (
        "CREATE RULE r5 AS ON UPDATE TO rb DO ALSO SELECT old.b, new.b",
        "C CREATE RULE",
    ),
    (
        "UPDATE rb SET b = b + 1 WHERE b = 7",
        "T b:23 b:23\nD 7|8\nC SELECT 1\nC UPDATE 1",
    ),
    (
        "CREATE TABLE rc (c int); CREATE TABLE ro (o int)",
        "C CREATE TABLE\nC CREATE TABLE",
    ),
    (
        "CREATE RULE i1 AS ON INSERT TO rc DO INSTEAD INSERT INTO ro VALUES (new.c), (new.c)",
        "C CREATE RULE",
    ),
    ("INSERT INTO rc VALUES (5), (6)", "C INSERT 0 4"),
];

#[test]
fn a_rules_select_returns_its_rows_ahead_of_the_statement() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in CASES {
        assert_eq!(simple(&mut s, sql), want, "{sql}");
    }
    let tail = [
        (
            "CREATE TABLE rd (d int); CREATE RULE i2 AS ON INSERT TO rd DO INSTEAD SELECT new.d + 1 AS y",
            "C CREATE TABLE\nC CREATE RULE",
        ),
        (
            "INSERT INTO rd VALUES (5), (6)",
            "T y:23\nD 6\nD 7\nC SELECT 2\nC INSERT 0 0",
        ),
        // a rule fired by another rule's command answers once for all its rows
        (
            "CREATE TABLE na (a int); CREATE TABLE nb (b int); \
             CREATE RULE n1 AS ON INSERT TO na DO ALSO INSERT INTO nb VALUES (new.a + 100); \
             CREATE RULE n2 AS ON INSERT TO nb DO ALSO SELECT new.b AS inner_b",
            "C CREATE TABLE\nC CREATE TABLE\nC CREATE RULE\nC CREATE RULE",
        ),
        (
            "INSERT INTO na VALUES (1), (2)",
            "T inner_b:23\nD 101\nD 102\nC SELECT 2\nC INSERT 0 2",
        ),
        // a command naming neither row changes each of its rows once
        (
            "CREATE TABLE rp (p int); INSERT INTO rp VALUES (5), (5), (6); \
             CREATE TABLE re (e int); INSERT INTO re VALUES (1), (2)",
            "C CREATE TABLE\nC INSERT 0 3\nC CREATE TABLE\nC INSERT 0 2",
        ),
        (
            "CREATE RULE i6 AS ON UPDATE TO re DO INSTEAD UPDATE rp SET p = p + 10 WHERE p > 0",
            "C CREATE RULE",
        ),
        ("UPDATE re SET e = 0", "C UPDATE 3"),
        (
            "CREATE RULE i7 AS ON DELETE TO re DO INSTEAD DELETE FROM rp WHERE p = 16",
            "C CREATE RULE",
        ),
        ("DELETE FROM re", "C DELETE 1"),
        (
            "SELECT string_agg(p::text, ',' ORDER BY p) FROM rp",
            "T string_agg:25\nD 15,15\nC SELECT 1",
        ),
    ];
    for (sql, want) in tail {
        assert_eq!(simple(&mut s, sql), want, "{sql}");
    }
    // the extended protocol returns the statement's result alone
    assert_eq!(
        extended(&mut s, "INSERT INTO ra VALUES ($1::int, 'e')", "6"),
        "C INSERT 0 1"
    );
    assert_eq!(
        extended(&mut s, "INSERT INTO rd VALUES ($1::int)", "6"),
        "C INSERT 0 0"
    );
    // and leaves nothing for the next statement
    assert_eq!(simple(&mut s, "INSERT INTO rb VALUES (1)"), "C INSERT 0 1");
    assert_eq!(
        simple(&mut s, "SELECT string_agg(a::text, ',' ORDER BY a) FROM ra"),
        "T string_agg:25\nD 1,2,3,4,6\nC SELECT 1"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
