//! 9.2.0 — a column of a user type reaches a client as PostgreSQL 18.6
//! names and encodes it.
//!
//! A composite column was described as jsonb, an array of an enum as
//! text[], an array of a composite as jsonb, an array of a domain as the
//! domain's scalar base type, a whole-row reference as text and a field
//! of a composite as text; a binary result of a composite failed outright.
//! The binary forms expected are PostgreSQL's `record_send` and
//! `array_send` for the same values, with this server's oids.

use crate::common;
use crate::e2e_pg_extended::{
    cells, local_spawn, open, read_message, read_until_ready, send_bind_binary_results,
    send_execute, send_msg, send_parse, send_query, send_sync, unique_tmpdir,
};

/// The type oids a RowDescription names.
fn row_type_oids(body: &[u8]) -> Vec<u32> {
    let n = u16::from_be_bytes([body[0], body[1]]) as usize;
    let mut at = 2;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        at += body[at..].iter().position(|b| *b == 0).unwrap() + 1 + 6;
        out.push(u32::from_be_bytes([
            body[at],
            body[at + 1],
            body[at + 2],
            body[at + 3],
        ]));
        at += 4 + 2 + 4 + 2;
    }
    out
}

pub(crate) fn simple(
    s: &mut std::net::TcpStream,
    sql: &str,
) -> (Vec<u32>, Vec<Vec<Option<Vec<u8>>>>) {
    send_query(s, sql);
    let mut oids = Vec::new();
    let mut rows = Vec::new();
    for m in read_until_ready(s) {
        match m.ty {
            b'T' => oids = row_type_oids(&m.body),
            b'D' => rows.push(cells(&m.body)),
            b'E' => panic!("{sql}: {}", String::from_utf8_lossy(&m.body)),
            _ => {}
        }
    }
    (oids, rows)
}

/// The type oids a Describe of the statement names.
pub(crate) fn described(s: &mut std::net::TcpStream, sql: &str) -> Vec<u32> {
    // a held name refuses a new parse, as on postgres
    send_msg(s, b'C', b"Sd\0");
    send_parse(s, "d", sql);
    send_msg(s, b'D', b"Sd\0");
    send_sync(s);
    let mut oids = Vec::new();
    for m in read_until_ready(s) {
        match m.ty {
            b'T' => oids = row_type_oids(&m.body),
            b'E' => panic!("{sql}: {}", String::from_utf8_lossy(&m.body)),
            _ => {}
        }
    }
    oids
}

pub(crate) fn text(cell: &Option<Vec<u8>>) -> String {
    String::from_utf8(cell.clone().unwrap()).unwrap()
}

pub(crate) fn binary(s: &mut std::net::TcpStream, sql: &str) -> Vec<Vec<Option<Vec<u8>>>> {
    // a held name refuses a new parse, as on postgres
    send_msg(s, b'C', b"Sw\0");
    send_parse(s, "w", sql);
    send_bind_binary_results(s, "wp", "w");
    send_execute(s, "wp");
    send_sync(s);
    let mut rows = Vec::new();
    loop {
        let m = read_message(s);
        match m.ty {
            b'D' => rows.push(cells(&m.body)),
            b'E' => panic!("{sql}: {}", String::from_utf8_lossy(&m.body)),
            b'Z' => return rows,
            _ => {}
        }
    }
}

fn be(n: i64) -> Vec<u8> {
    i32::try_from(n).unwrap().to_be_bytes().to_vec()
}

/// One field or element: its length and bytes, or -1 for NULL.
fn item(bytes: Option<Vec<u8>>) -> Vec<u8> {
    match bytes {
        None => be(-1),
        Some(b) => [be(b.len() as i64), b].concat(),
    }
}

fn record(fields: Vec<(u32, Option<Vec<u8>>)>) -> Vec<u8> {
    let mut out = be(fields.len() as i64);
    for (oid, f) in fields {
        out.extend(be(i64::from(oid)));
        out.extend(item(f));
    }
    out
}

fn array(elem: u32, items: Vec<Option<Vec<u8>>>) -> Vec<u8> {
    let has_null = items.iter().any(Option::is_none);
    let mut out = [be(1), be(i64::from(has_null)), be(i64::from(elem))].concat();
    out.extend(be(items.len() as i64));
    out.extend(be(1));
    for i in items {
        out.extend(item(i));
    }
    out
}

#[test]
fn a_user_type_column_is_named_and_encoded_as_postgres_does() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE TYPE mood AS ENUM ('a','b')",
        "CREATE DOMAIN pos AS int CHECK (VALUE > 0)",
        "CREATE TYPE pair AS (x int, y text)",
        "CREATE TABLE u (id int, m mood, p pos, c pair, ma mood[], ca pair[], pa pos[])",
        "INSERT INTO u VALUES (1, 'a', 3, ROW(1,'q'), ARRAY['a','b']::mood[], \
         ARRAY[ROW(2,'r')::pair], ARRAY[4]::pos[])",
        "INSERT INTO u VALUES (2, NULL, NULL, ROW(NULL, NULL), NULL, NULL, NULL)",
    ] {
        simple(&mut s, sql);
    }
    let (_, rows) = simple(
        &mut s,
        "SELECT 'mood'::regtype::oid, 'pos'::regtype::oid, 'pair'::regtype::oid, \
         '_mood'::regtype::oid, '_pair'::regtype::oid, '_pos'::regtype::oid, 'u'::regtype::oid",
    );
    let oid: Vec<u32> = rows[0].iter().map(|c| text(c).parse().unwrap()).collect();
    let [mood, pos, pair, mood_a, pair_a, pos_a, row_u] = oid[..] else {
        panic!("{oid:?}")
    };
    // the row stream's RowDescription, and Describe's
    for (sql, want) in [
        (
            "SELECT m, p, c, ma, ca, pa FROM u",
            vec![mood, 23, pair, mood_a, pair_a, pos_a],
        ),
        ("SELECT u FROM u", vec![row_u]),
        ("SELECT (c).x, (c).y FROM u", vec![23, 25]),
    ] {
        assert_eq!(simple(&mut s, sql).0, want, "{sql}");
        assert_eq!(described(&mut s, sql), want, "{sql} described");
    }

    let int = |n: i64| Some(be(n));
    let txt = |t: &str| Some(t.as_bytes().to_vec());
    let pair_1q = record(vec![(23, int(1)), (25, txt("q"))]);
    let pair_2r = record(vec![(23, int(2)), (25, txt("r"))]);
    let mood_ab = array(mood, vec![txt("a"), txt("b")]);
    let pairs = array(pair, vec![Some(pair_2r)]);
    let poss = array(pos, vec![int(4)]);
    let rows = binary(&mut s, "SELECT c, ma, ca, pa FROM u ORDER BY id");
    assert_eq!(
        rows[0],
        [
            Some(pair_1q.clone()),
            Some(mood_ab.clone()),
            Some(pairs.clone()),
            Some(poss.clone())
        ]
    );
    assert_eq!(
        rows[1],
        [Some(record(vec![(23, None), (25, None)])), None, None, None]
    );
    let whole = record(vec![
        (23, int(1)),
        (mood, txt("a")),
        (pos, int(3)),
        (pair, Some(pair_1q.clone())),
        (mood_a, Some(mood_ab)),
        (pair_a, Some(pairs)),
        (pos_a, Some(poss)),
    ]);
    assert_eq!(
        binary(&mut s, "SELECT u FROM u WHERE id = 1"),
        [[Some(whole)]]
    );
    // an anonymous record's field of a user type is laid out as that type
    let anon = record(vec![(23, int(1)), (pair, Some(pair_1q))]);
    let rows = binary(&mut s, "SELECT ROW(id, c) FROM u WHERE id = 1");
    assert_eq!(rows, [[Some(anon)]]);
}

#[test]
fn a_type_made_in_the_open_transaction_is_named_and_encoded() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "BEGIN",
        "CREATE TYPE pair AS (x int, y text)",
        "CREATE TABLE t (c pair)",
        "INSERT INTO t VALUES (ROW(5, 'z'))",
    ] {
        simple(&mut s, sql);
    }
    let (_, rows) = simple(&mut s, "SELECT 'pair'::regtype::oid");
    let pair: u32 = text(&rows[0][0]).parse().unwrap();
    assert_eq!(simple(&mut s, "SELECT c FROM t").0, [pair]);
    let rows = binary(&mut s, "SELECT c FROM t");
    let want = record(vec![(23, Some(be(5))), (25, Some(b"z".to_vec()))]);
    assert_eq!(rows, [[Some(want)]]);
    simple(&mut s, "ROLLBACK");
}

pub(crate) fn unhex(h: &str) -> Vec<u8> {
    (0..h.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap())
        .collect()
}

/// An anonymous record is `record` (2249); its fields carry the types of
/// the expressions that made them, a string or NULL constant `unknown`
/// (705). The bytes are PostgreSQL 18.6's `record_send` of each.
#[test]
fn an_anonymous_record_is_a_record_with_its_fields_types() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    simple(&mut s, "CREATE TABLE t (i int, s text, n numeric, d date)");
    simple(&mut s, "INSERT INTO t VALUES (1, 'q', 1.5, '2026-01-02')");
    for (sql, pg) in [
        (
            "SELECT ROW(1, 'x')",
            "00000002000000170000000400000001000002c10000000178",
        ),
        (
            "SELECT ROW(1, 'x'::text, NULL, 1.5)",
            "00000004000000170000000400000001000000190000000178000002c1ffffffff000006a4\
             0000000c000200000000000100011388",
        ),
        (
            "SELECT ROW(i, s, n, d) FROM t",
            "00000004000000170000000400000001000000190000000171000006a40000000c00020000\
             00000001000113880000043a000000040000251a",
        ),
        (
            "SELECT ROW(ROW(1), 2)",
            "00000002000008c90000001000000001000000170000000400000001000000170000000400000002",
        ),
    ] {
        assert_eq!(simple(&mut s, sql).0, [2249], "{sql}");
        assert_eq!(described(&mut s, sql), [2249], "{sql} described");
        assert_eq!(binary(&mut s, sql), [[Some(unhex(pg))]], "{sql}");
    }
}
