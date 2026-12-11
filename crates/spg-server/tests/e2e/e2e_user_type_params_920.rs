//! 9.2.0 — the parameters of a statement are typed as PostgreSQL 18.6
//! deduces them, user types included, and a binary parameter of a user
//! type is read in PostgreSQL's binary format.
//!
//! A parameter for an enum column was described as text, one for a
//! composite as jsonb, `$1::int` as text; a driver that encodes by the
//! described type (asyncpg) sent jsonb bytes for a composite. A binary
//! parameter of a user type's oid was refused.

use crate::common;
use crate::e2e_pg_extended::{
    local_spawn, open, read_message, read_until_ready, send_execute, send_msg, send_parse,
    send_query, send_sync, unique_tmpdir,
};

fn ok(s: &mut std::net::TcpStream, sql: &str) -> Vec<String> {
    send_query(s, sql);
    let mut rows = Vec::new();
    for m in read_until_ready(s) {
        match m.ty {
            b'E' => panic!("{sql}: {}", String::from_utf8_lossy(&m.body)),
            b'D' => rows.push(crate::e2e_pg_extended::cells(&m.body)),
            _ => {}
        }
    }
    rows.into_iter()
        .map(|r| {
            r.into_iter()
                .map(|c| c.map_or("NULL".into(), |b| String::from_utf8(b).unwrap()))
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect()
}

/// The parameter oids a Describe of `sql`, Parsed with none declared, names.
pub(crate) fn param_oids(s: &mut std::net::TcpStream, sql: &str) -> Vec<u32> {
    described(s, sql).0
}

/// The parameter and column type oids a Describe of `sql` names.
fn described(s: &mut std::net::TcpStream, sql: &str) -> (Vec<u32>, Vec<u32>) {
    // a held name refuses a new parse, as on postgres; the bind after this reads "p"
    send_msg(s, b'C', b"Sp\0");
    send_parse(s, "p", sql);
    send_msg(s, b'D', b"Sp\0");
    send_sync(s);
    let mut oids = Vec::new();
    let mut cols = Vec::new();
    for m in read_until_ready(s) {
        match m.ty {
            b'T' => {
                let mut at = 2;
                for _ in 0..u16::from_be_bytes([m.body[0], m.body[1]]) {
                    at += m.body[at..].iter().position(|b| *b == 0).unwrap() + 7;
                    let b = &m.body[at..at + 4];
                    cols.push(u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
                    at += 12;
                }
            }
            b't' => {
                oids = m.body[2..]
                    .chunks(4)
                    .map(|c| u32::from_be_bytes([c[0], c[1], c[2], c[3]]))
                    .collect();
            }
            b'E' => panic!("{sql}: {}", String::from_utf8_lossy(&m.body)),
            _ => {}
        }
    }
    (oids, cols)
}

fn be(n: i64) -> Vec<u8> {
    i32::try_from(n).unwrap().to_be_bytes().to_vec()
}

fn item(b: Option<&[u8]>) -> Vec<u8> {
    b.map_or(be(-1), |b| [be(b.len() as i64), b.to_vec()].concat())
}

fn record(fields: &[(u32, Option<&[u8]>)]) -> Vec<u8> {
    let mut out = be(fields.len() as i64);
    for (oid, f) in fields {
        out.extend(be(i64::from(*oid)));
        out.extend(item(*f));
    }
    out
}

fn array(elem: u32, items: &[Option<&[u8]>]) -> Vec<u8> {
    let nulls = items.iter().any(Option::is_none);
    let mut out = [be(1), be(i64::from(nulls)), be(i64::from(elem))].concat();
    out.extend([be(items.len() as i64), be(1)].concat());
    for i in items {
        out.extend(item(*i));
    }
    out
}

/// Bind every parameter in the binary format, run the statement.
pub(crate) fn run_binary(s: &mut std::net::TcpStream, params: &[Vec<u8>]) {
    let mut body = b"\0p\0".to_vec();
    body.extend(1u16.to_be_bytes());
    body.extend(1i16.to_be_bytes());
    body.extend((params.len() as u16).to_be_bytes());
    for p in params {
        body.extend(item(Some(p)));
    }
    body.extend(0u16.to_be_bytes());
    send_msg(s, b'B', &body);
    send_execute(s, "");
    send_sync(s);
    loop {
        let m = read_message(s);
        assert_ne!(m.ty, b'E', "{}", String::from_utf8_lossy(&m.body));
        if m.ty == b'Z' {
            return;
        }
    }
}

#[test]
fn user_type_parameters_are_described_and_read_in_binary() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE TYPE mood AS ENUM ('a', 'b', 'true')",
        "CREATE DOMAIN pos AS int CHECK (VALUE > 0)",
        "CREATE TYPE pair AS (x int, y text)",
        "CREATE TABLE u (id int, m mood, p pos, c pair, ma mood[], ca pair[], pa pos[])",
    ] {
        ok(&mut s, sql);
    }
    let types = ok(
        &mut s,
        "SELECT 'mood'::regtype::oid, 'pos'::regtype::oid, 'pair'::regtype::oid, \
         '_mood'::regtype::oid, '_pair'::regtype::oid, '_pos'::regtype::oid",
    );
    let oid: Vec<u32> = types[0].split('|').map(|o| o.parse().unwrap()).collect();
    let [mood, pos, pair, mood_a, pair_a, pos_a] = oid[..] else {
        panic!("{oid:?}")
    };
    let insert = "INSERT INTO u VALUES ($1, $2, $3, $4, $5, $6, $7)";
    assert_eq!(
        param_oids(&mut s, insert),
        [23, mood, pos, pair, mood_a, pair_a, pos_a]
    );
    // the columns too: a parameter takes the other operand's type, and
    // a CASE the type of its arms that are not parameters
    let both = described(
        &mut s,
        "SELECT $1::int, $2::date, $3::pair, $4::mood[], $5 + 1",
    );
    assert_eq!(both.0, [23, 1082, pair, mood_a, 23]);
    assert_eq!(both.1, [23, 1082, pair, mood_a, 23]);
    let case = described(&mut s, "SELECT CASE WHEN id > 0 THEN $1 ELSE 0 END FROM u");
    assert_eq!(case, (vec![23], vec![23]));

    // in an expression a domain is its base type; a composite compares as
    // a record; ANY takes an array; the arms of CASE and the arguments of
    // coalesce share a type
    for (sql, want) in [
        ("SELECT id FROM u WHERE p = $1", vec![23]),
        ("UPDATE u SET p = $1", vec![pos]),
        (
            "SELECT id FROM u WHERE id = ANY($1) OR id IN ($2) OR c = $3",
            vec![1007, 23, 2249],
        ),
        (
            "SELECT coalesce($1, id), CASE WHEN id > 0 THEN $2 ELSE 0 END, coalesce($3, p) FROM u",
            vec![23, 23, 23],
        ),
        (
            "SELECT 1 FROM u a JOIN u b ON a.id = b.id WHERE b.p = $1 AND a.m = $2",
            vec![23, mood],
        ),
    ] {
        assert_eq!(param_oids(&mut s, sql), want, "{sql}");
    }

    param_oids(&mut s, insert);
    let odd = record(&[(23, Some(&be(3))), (25, Some(b"a b,\"c\\"))]);
    let r2 = record(&[(23, Some(&be(2))), (25, Some(b"r"))]);
    run_binary(
        &mut s,
        &[
            be(7),
            b"true".to_vec(),
            be(5),
            odd,
            array(mood, &[Some(b"a"), Some(b"b")]),
            array(pair, &[Some(&r2), None]),
            array(pos, &[Some(&be(4))]),
        ],
    );
    assert_eq!(
        ok(&mut s, "SELECT id, m, p, (c).x, (c).y, ma, ca, pa FROM u"),
        ["7|true|5|3|a b,\"c\\|{a,b}|{\"(2,r)\",NULL}|{4}"]
    );

    // an enum label that looks like a boolean stays a label in the text
    // format too
    param_oids(&mut s, "INSERT INTO u (id, m) VALUES (8, $1)");
    let mut body = b"\0p\0".to_vec();
    body.extend([0u8, 0, 0, 1]);
    body.extend(item(Some(b"true")));
    body.extend(0u16.to_be_bytes());
    send_msg(&mut s, b'B', &body);
    send_execute(&mut s, "");
    send_sync(&mut s);
    for m in read_until_ready(&mut s) {
        assert_ne!(m.ty, b'E', "{}", String::from_utf8_lossy(&m.body));
    }
    assert_eq!(ok(&mut s, "SELECT m FROM u WHERE id = 8"), ["true"]);
}
