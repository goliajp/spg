//! 9.2.0 — a refused call of a built-in is pointed at where the client
//! wrote it, whatever the statement holds before it: WITH queries, a
//! subquery, a derived table, RETURNING, a MERGE's source. Positions are
//! PostgreSQL 18.6's. Each statement is sent four times: with both tables
//! empty by a simple query and by Parse, then with a row in each, again by
//! both; an answer other than a refusal is the one SPG gave before.

use std::net::TcpStream;

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{PgMessage, field, query, read_until_ready, send_msg};
use crate::e2e_table_locks_920::{ok, unique_dir};

/// What one send is expected to answer.
#[derive(Clone, Copy)]
enum Cell {
    /// `42883`, `function <call> does not exist`, at the position.
    R(&'static str, usize),
    /// The rows and command tag, or `PC` for a ParseComplete.
    A(&'static str),
}
use Cell::{A, R};

type Case = (&'static str, [Cell; 4]);

fn answer(msgs: &[PgMessage]) -> Result<String, &PgMessage> {
    if let Some(e) = msgs.iter().find(|m| m.ty == b'E') {
        return Err(e);
    }
    let mut out = String::new();
    for m in msgs {
        match m.ty {
            b'1' => out.push_str("PC"),
            b'D' => {
                let n = u16::from_be_bytes([m.body[0], m.body[1]]);
                let mut at = 2;
                let mut vals = Vec::new();
                for _ in 0..n {
                    let len = i32::from_be_bytes(m.body[at..at + 4].try_into().unwrap());
                    at += 4;
                    let len = usize::try_from(len).unwrap_or(0);
                    vals.push(String::from_utf8_lossy(&m.body[at..at + len]).into_owned());
                    at += len;
                }
                out.push_str(&vals.join("|"));
                out.push(' ');
            }
            b'C' => out.push_str(field_text(&m.body)),
            _ => {}
        }
    }
    Ok(out)
}

fn field_text(body: &[u8]) -> &str {
    std::str::from_utf8(&body[..body.len() - 1]).unwrap()
}

fn parse(s: &mut TcpStream, sql: &str) -> Vec<PgMessage> {
    let mut body = vec![0];
    body.extend_from_slice(sql.as_bytes());
    body.extend_from_slice(&[0, 0, 0]);
    send_msg(s, b'P', &body);
    send_msg(s, b'S', &[]);
    read_until_ready(s)
}

/// Sends every case four times; the number of sends refused.
fn sends(cases: &[Case]) -> usize {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "CREATE TABLE ej (a text, b text)");
    ok(&mut s, "CREATE TABLE vt (a int, w text)");
    let mut refused = 0;
    for filled in [false, true] {
        if filled {
            ok(&mut s, "INSERT INTO ej VALUES ('p', 'q')");
            ok(&mut s, "INSERT INTO vt VALUES (1, 'k')");
        }
        for (sql, cells) in cases {
            for by_parse in [false, true] {
                let want = cells[usize::from(filled) * 2 + usize::from(by_parse)];
                let msgs = if by_parse {
                    parse(&mut s, sql)
                } else {
                    query(&mut s, sql)
                };
                let how = format!("{sql} (rows {filled}, parse {by_parse})");
                match (want, answer(&msgs)) {
                    (R(call, p), Err(e)) => {
                        let said = format!("function {call} does not exist");
                        assert_eq!(field(&e.body, b'C').as_deref(), Some("42883"), "{how}");
                        assert_eq!(field(&e.body, b'M'), Some(said), "{how}");
                        assert_eq!(field(&e.body, b'P'), Some(p.to_string()), "{how}");
                        refused += 1;
                    }
                    (A(a), Ok(got)) => assert_eq!(got, a, "{how}"),
                    (R(..), Ok(got)) => panic!("{how}: answered {got}"),
                    (A(a), Err(e)) => {
                        panic!("{how}: refused, not {a}: {:?}", field(&e.body, b'M'))
                    }
                }
                let n = if filled { "1" } else { "0" };
                for t in ["ej", "vt"] {
                    let count = query(&mut s, &format!("SELECT count(*) FROM {t}"));
                    assert_eq!(answer(&count).ok(), Some(format!("{n} SELECT 1")), "{how}");
                }
            }
        }
    }
    refused
}

#[test]
fn a_call_refused_after_a_with_query_is_pointed_at() {
    #[rustfmt::skip]
    const CASES: &[Case] = &[
        ("WITH q AS (SELECT length('x')) SELECT length(7)", [R("length(integer)", 39), R("length(integer)", 39), R("length(integer)", 39), R("length(integer)", 39)]),
        ("WITH q AS (SELECT length('x')), r AS (SELECT length('yy')) SELECT length(7)", [R("length(integer)", 67), R("length(integer)", 67), R("length(integer)", 67), R("length(integer)", 67)]),
        ("WITH q AS (WITH i AS (SELECT length('x')) SELECT * FROM i) SELECT length(7)", [R("length(integer)", 67), R("length(integer)", 67), R("length(integer)", 67), R("length(integer)", 67)]),
        ("WITH RECURSIVE r(n) AS (SELECT length('x') UNION ALL SELECT n + 1 FROM r WHERE n < 3) SELECT length(7) FROM r", [R("length(integer)", 94), R("length(integer)", 94), R("length(integer)", 94), R("length(integer)", 94)]),
        ("PREPARE p1 AS WITH q AS (SELECT length('x')) SELECT length(7)", [R("length(integer)", 53), A("PC"), R("length(integer)", 53), A("PC")]),
        ("WITH q AS (SELECT length('x')) UPDATE vt SET w = length(7)", [A("UPDATE 0"), A("PC"), R("length(integer)", 50), A("PC")]),
        ("WITH q AS (SELECT length('x')) UPDATE vt SET w = 'k' WHERE length(7) > 0", [A("UPDATE 0"), A("PC"), R("length(integer)", 60), A("PC")]),
        ("WITH q AS (SELECT length('x')) DELETE FROM vt WHERE length(7) > 0", [A("DELETE 0"), A("PC"), R("length(integer)", 53), A("PC")]),
        ("WITH q AS (SELECT length('x')), w AS (INSERT INTO ej VALUES (length(7)) RETURNING a) SELECT 1", [R("length(integer)", 62), A("PC"), R("length(integer)", 62), A("PC")]),
        ("WITH q AS (SELECT length('x')) INSERT INTO ej VALUES (length(7))", [R("length(integer)", 55), A("PC"), R("length(integer)", 55), A("PC")]),
        ("WITH q AS (SELECT length('x')), m AS (MERGE INTO vt USING (SELECT 1 AS a) s ON vt.a = s.a WHEN MATCHED THEN UPDATE SET w = length(7)) SELECT 1", [R("length(integer)", 124), A("PC"), R("length(integer)", 124), A("PC")]),
        ("WITH q AS (SELECT length('x')) MERGE INTO vt USING (SELECT 1 AS a) s ON vt.a = s.a WHEN MATCHED THEN UPDATE SET w = length(7)", [R("length(integer)", 117), A("PC"), R("length(integer)", 117), A("PC")]),
    ];
    assert_eq!(CASES.len(), 12);
    assert_eq!(sends(CASES), 12 + 9 + 4 + 4);
}

#[test]
fn a_call_refused_elsewhere_in_the_text_is_pointed_at() {
    #[rustfmt::skip]
    const CASES: &[Case] = &[
        ("WITH q AS (SELECT length('x') AS n) SELECT length(7) FROM ej", [R("length(integer)", 44), R("length(integer)", 44), R("length(integer)", 44), R("length(integer)", 44)]),
        ("WITH q AS (WITH i AS (SELECT length('x')) SELECT length(7) FROM i) SELECT 1", [R("length(integer)", 50), R("length(integer)", 50), R("length(integer)", 50), R("length(integer)", 50)]),
        ("WITH RECURSIVE r(n) AS (SELECT length('x') UNION ALL SELECT length(7) FROM r WHERE n < 3) SELECT n FROM r", [R("length(integer)", 61), A("PC"), R("length(integer)", 61), A("PC")]),
        ("WITH q AS (SELECT length('x')), r AS (SELECT length(7)) SELECT 1", [R("length(integer)", 46), R("length(integer)", 46), R("length(integer)", 46), R("length(integer)", 46)]),
        ("WITH q AS (SELECT LENGTH('x')) SELECT Length(7)", [R("length(integer)", 39), R("length(integer)", 39), R("length(integer)", 39), R("length(integer)", 39)]),
        ("WITH length AS (SELECT 1) SELECT length(7)", [R("length(integer)", 34), R("length(integer)", 34), R("length(integer)", 34), R("length(integer)", 34)]),
        ("SELECT length('x') AS length, length(7)", [R("length(integer)", 31), R("length(integer)", 31), R("length(integer)", 31), R("length(integer)", 31)]),
        ("WITH length(a) AS (SELECT 1) SELECT length(7)", [R("length(integer)", 37), R("length(integer)", 37), R("length(integer)", 37), R("length(integer)", 37)]),
        ("UPDATE vt SET a = length('x') WHERE a > 0 RETURNING length(7)", [R("length(integer)", 53), R("length(integer)", 53), R("length(integer)", 53), R("length(integer)", 53)]),
        ("WITH q AS (SELECT length('x')), u AS (UPDATE vt SET w = length(7) RETURNING a) SELECT 1", [A("1 SELECT 1"), A("PC"), R("length(integer)", 57), A("PC")]),
        ("WITH q AS (SELECT length('x') AS n) UPDATE vt SET w = 'k' FROM q WHERE length(7) > 0", [R("length(integer)", 72), R("length(integer)", 72), R("length(integer)", 72), R("length(integer)", 72)]),
        ("WITH q AS (SELECT length('x')) UPDATE vt SET w = 'k' RETURNING length(7)", [A("UPDATE 0"), A("PC"), R("length(integer)", 64), A("PC")]),
        ("DELETE FROM vt WHERE length('x') > 0 RETURNING length(7)", [R("length(integer)", 48), R("length(integer)", 48), R("length(integer)", 48), R("length(integer)", 48)]),
        ("WITH q AS (SELECT length('x')), d AS (DELETE FROM vt WHERE length(7) > 0 RETURNING a) SELECT 1", [A("1 SELECT 1"), A("PC"), R("length(integer)", 60), A("PC")]),
        ("WITH q AS (SELECT length('x')), w AS (INSERT INTO ej SELECT length(7) RETURNING a) SELECT 1", [R("length(integer)", 61), A("PC"), R("length(integer)", 61), A("PC")]),
        ("WITH q AS (SELECT length('x')), w AS (WITH z AS (SELECT length('yy')) INSERT INTO ej VALUES (length(7)) RETURNING a) SELECT 1", [R("length(integer)", 94), A("PC"), R("length(integer)", 94), A("PC")]),
        ("WITH q AS (SELECT length('x')) INSERT INTO ej SELECT length(7)", [R("length(integer)", 54), A("PC"), R("length(integer)", 54), A("PC")]),
        ("INSERT INTO ej VALUES (length('x')) RETURNING length(7)", [R("length(integer)", 47), R("length(integer)", 47), R("length(integer)", 47), R("length(integer)", 47)]),
        ("WITH q AS (SELECT length('x')), w AS (INSERT INTO ej VALUES (length(7))) SELECT 1", [R("length(integer)", 62), A("PC"), R("length(integer)", 62), A("PC")]),
        ("WITH m AS (MERGE INTO vt USING (SELECT length('ab') AS a) s ON vt.a = length(7) WHEN MATCHED THEN DELETE RETURNING vt.a) SELECT 1", [R("length(integer)", 71), A("PC"), R("length(integer)", 71), A("PC")]),
        ("WITH q AS (SELECT length('x')), m AS (MERGE INTO vt USING (SELECT 1 AS a) s ON vt.a = s.a WHEN NOT MATCHED THEN INSERT VALUES (length(7), 'k') RETURNING vt.a) SELECT 1", [R("length(integer)", 128), A("PC"), R("length(integer)", 128), A("PC")]),
        ("WITH q AS (SELECT length('x')), m AS (MERGE INTO vt USING (SELECT 1 AS a) s ON vt.a = length(7) WHEN MATCHED THEN DELETE) SELECT 1", [R("length(integer)", 87), A("PC"), R("length(integer)", 87), A("PC")]),
        ("SELECT length('x'), (SELECT length(7))", [R("length(integer)", 29), R("length(integer)", 29), R("length(integer)", 29), R("length(integer)", 29)]),
        ("SELECT (SELECT length('x')), length(7)", [R("length(integer)", 30), R("length(integer)", 30), R("length(integer)", 30), R("length(integer)", 30)]),
        ("SELECT 1 FROM ej JOIN vt ON length('x') > 0 WHERE length(7) > 0", [R("length(integer)", 51), R("length(integer)", 51), R("length(integer)", 51), R("length(integer)", 51)]),
        ("SELECT n FROM (SELECT length('x') AS n) d WHERE length(7) > 0", [R("length(integer)", 49), R("length(integer)", 49), R("length(integer)", 49), R("length(integer)", 49)]),
        ("SELECT length('x') FROM ej UNION ALL SELECT length(7) FROM ej", [A("SELECT 0"), A("PC"), R("length(integer)", 45), A("PC")]),
        ("SELECT length('x') FROM ej GROUP BY 1 HAVING length(7) > 0 ORDER BY 1", [R("length(integer)", 46), R("length(integer)", 46), R("length(integer)", 46), R("length(integer)", 46)]),
        ("SELECT 1 FROM ej WHERE EXISTS (SELECT length('x') FROM vt WHERE length(7) > 0)", [R("length(integer)", 65), R("length(integer)", 65), R("length(integer)", 65), R("length(integer)", 65)]),
    ];
    assert_eq!(CASES.len(), 29);
    assert_eq!(sends(CASES), 29 + 25 + 17 + 17);
}

#[test]
fn a_call_with_a_clock_or_typed_argument_is_pointed_at() {
    #[rustfmt::skip]
    const CASES: &[Case] = &[
        ("WITH q AS (SELECT upper('x')) SELECT upper(now())", [R("upper(timestamp with time zone)", 38), R("upper(timestamp with time zone)", 38), R("upper(timestamp with time zone)", 38), R("upper(timestamp with time zone)", 38)]),
        ("WITH q AS (SELECT abs('1')) SELECT abs('q'::text)", [R("abs(text)", 36), R("abs(text)", 36), R("abs(text)", 36), R("abs(text)", 36)]),
        ("WITH q AS (SELECT substr('abc', 2)) SELECT substr(1, 2)", [R("substr(integer, integer)", 44), R("substr(integer, integer)", 44), R("substr(integer, integer)", 44), R("substr(integer, integer)", 44)]),
        ("WITH q AS (SELECT md5('x')) SELECT md5(5)", [R("md5(integer)", 36), R("md5(integer)", 36), R("md5(integer)", 36), R("md5(integer)", 36)]),
        ("WITH q AS (SELECT lower('X')) SELECT lower(true)", [R("lower(boolean)", 38), R("lower(boolean)", 38), R("lower(boolean)", 38), R("lower(boolean)", 38)]),
        ("WITH q AS (SELECT upper('x')) SELECT upper(current_date)", [R("upper(date)", 38), R("upper(date)", 38), R("upper(date)", 38), R("upper(date)", 38)]),
        ("WITH q AS (SELECT length('2026-12-22')) SELECT length(current_date)", [R("length(date)", 48), R("length(date)", 48), R("length(date)", 48), R("length(date)", 48)]),
        ("WITH q AS (SELECT upper('x')) UPDATE vt SET w = upper(now())", [A("UPDATE 0"), A("PC"), R("upper(timestamp with time zone)", 49), A("PC")]),
        ("SELECT upper('x'), upper(now())", [R("upper(timestamp with time zone)", 20), R("upper(timestamp with time zone)", 20), R("upper(timestamp with time zone)", 20), R("upper(timestamp with time zone)", 20)]),
        ("WITH q AS (SELECT upper('x')) SELECT upper(current_timestamp)", [R("upper(timestamp with time zone)", 38), R("upper(timestamp with time zone)", 38), R("upper(timestamp with time zone)", 38), R("upper(timestamp with time zone)", 38)]),
        ("WITH q AS (SELECT upper('x')) DELETE FROM vt WHERE upper(now()) = 'a'", [A("DELETE 0"), A("PC"), R("upper(timestamp with time zone)", 52), A("PC")]),
        ("WITH q AS (SELECT upper('x')) INSERT INTO vt VALUES (1, upper(now()))", [R("upper(timestamp with time zone)", 57), A("PC"), R("upper(timestamp with time zone)", 57), A("PC")]),
        ("WITH q AS (SELECT upper('x')) SELECT upper(now()) FROM ej", [R("upper(timestamp with time zone)", 38), R("upper(timestamp with time zone)", 38), R("upper(timestamp with time zone)", 38), R("upper(timestamp with time zone)", 38)]),
        // PostgreSQL 39: an argument a client's text does not type as written
        // (an operator, a unary minus) is refused by the evaluator over a row, at
        // the first word of the name
        ("WITH q AS (SELECT length('x')) SELECT length(1 + 1)", [R("length(integer)", 19), A("PC"), R("length(integer)", 19), A("PC")]),
        // PostgreSQL 39: an argument a client's text does not type as written
        // (an operator, a unary minus) is refused by the evaluator over a row, at
        // the first word of the name
        ("WITH q AS (SELECT length('x')) SELECT length(-7)", [R("length(integer)", 19), A("PC"), R("length(integer)", 19), A("PC")]),
        // PostgreSQL 38: an argument a client's text does not type as written
        // (an operator, a unary minus) is refused by the evaluator over a row, at
        // the first word of the name
        ("WITH q AS (SELECT upper('x')) SELECT upper(now() + interval '1 day')", [R("upper(timestamp with time zone)", 19), A("PC"), R("upper(timestamp with time zone)", 19), A("PC")]),
        ("WITH q AS (SELECT length('x')) SELECT length(CAST(7 AS int))", [R("length(integer)", 39), R("length(integer)", 39), R("length(integer)", 39), R("length(integer)", 39)]),
        // PostgreSQL says `without time zone` at 38 on all four; unfolded,
        // `localtimestamp` is judged `with time zone`
        ("WITH q AS (SELECT upper('x')) SELECT upper(localtimestamp)", [R("upper(timestamp without time zone)", 19), R("upper(timestamp with time zone)", 38), R("upper(timestamp without time zone)", 19), R("upper(timestamp with time zone)", 38)]),
        ("WITH q AS (SELECT upper('x')) SELECT upper(DATE '2026-01-01')", [R("upper(date)", 38), R("upper(date)", 38), R("upper(date)", 38), R("upper(date)", 38)]),
    ];
    assert_eq!(CASES.len(), 19);
    assert_eq!(sends(CASES), 19 + 17 + 13 + 13);
}
