//! 9.2.0 — a value turned into text or into a literal is written as its
//! type's text output, never as an internal structure dump.
//!
//! Four places wrote a value through its debug form: a MERGE's INSERT
//! action (a `time` source column became `Time(36672000000)` and the
//! insert failed), a RAISE argument (`Numeric { scaled: 150, … }`), a
//! `json_build_object` key and an argument spread by `VARIADIC`
//! (`Time(36000000000)`). A RAISE also wrote a boolean as `true` and a NULL
//! as nothing. Expected values are PostgreSQL 18.6's.

use std::net::TcpStream;

use crate::e2e_drop_column_920::{err, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

fn notice(s: &mut TcpStream, sql: &str) -> String {
    let msgs = query(s, sql);
    let n = msgs.iter().find(|m| m.ty == b'N').expect(sql);
    field(&n.body, b'M').unwrap_or_default()
}

#[test]
fn values_are_written_as_their_text() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let cols = "k int, t time, tz timestamptz, i inet, ba bool[], na numeric[], j jsonb, \
                iv interval, c char(3), tt timetz, m money, x xml";
    for sql in [
        format!("CREATE TABLE src ({cols})"),
        format!("CREATE TABLE dst ({cols})"),
        "INSERT INTO src VALUES (1, '10:11:12', '2026-01-02 03:04:05+00', '10.0.0.1', \
         '{t,f}', '{1.5,2}', '{\"a\":1}', '1 day 02:00', 'ab', '10:00+02', 12.5, '<a/>')"
            .to_string(),
        "MERGE INTO dst d USING src s ON d.k = s.k WHEN NOT MATCHED THEN INSERT VALUES \
         (s.k, s.t, s.tz, s.i, s.ba, s.na, s.j, s.iv, s.c, s.tt, s.m, s.x)"
            .to_string(),
    ] {
        ok(&mut s, &sql);
    }
    assert_eq!(
        ok(&mut s, "SELECT * FROM dst"),
        [
            "1|10:11:12|2026-01-02 03:04:05+00|10.0.0.1|{t,f}|{1.5,2}|{\"a\": 1}|1 day 02:00:00|\
          ab |10:00:00+02|$12.50|<a/>"
        ]
    );
    assert_eq!(
        notice(
            &mut s,
            "DO $$ DECLARE n numeric := 1.50; d date := '2026-01-02'; t time := '10:00'; \
             BEGIN RAISE NOTICE 'vals % % %', n, d, t; END $$"
        ),
        "vals 1.50 2026-01-02 10:00:00"
    );
    assert_eq!(
        notice(
            &mut s,
            "DO $$ BEGIN RAISE NOTICE 'a % b % c %', NULL::int, true, 1.5::float8; END $$"
        ),
        "a <NULL> b t c 1.5"
    );
    assert_eq!(
        err(
            &mut s,
            "DO $$ BEGIN RAISE NOTICE 'x' USING DETAIL = NULL; END $$"
        ),
        "22004 RAISE statement option cannot be null"
    );
    for (sql, message) in [
        ("DO $$ BEGIN ASSERT false, NULL; END $$", "assertion failed"),
        ("DO $$ BEGIN ASSERT false, 2.50::numeric; END $$", "2.50"),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some("P0004"), "{sql}");
        assert_eq!(field(&e.body, b'M').as_deref(), Some(message), "{sql}");
        assert_eq!(
            field(&e.body, b'W').as_deref(),
            Some("PL/pgSQL function inline_code_block line 1 at ASSERT"),
            "{sql}"
        );
    }
    // PostgreSQL's CONTEXT has a `SQL statement "SELECT 1/0"` line before this
    let msgs = query(&mut s, "DO $$ BEGIN EXECUTE 'SELECT 1/0'; END $$");
    let e = msgs.iter().find(|m| m.ty == b'E').expect("an error");
    let context = field(&e.body, b'W').unwrap_or_default();
    assert!(
        context.ends_with("PL/pgSQL function inline_code_block line 1 at EXECUTE"),
        "{context}"
    );
    for (sql, want) in [
        (
            "SELECT json_build_object('2026-01-02'::date, 1, 1.5::numeric, 2)",
            "{\"2026-01-02\" : 1, \"1.5\" : 2}",
        ),
        (
            "SELECT concat_ws(',', VARIADIC ARRAY['10:00'::time, '11:00'::time])",
            "10:00:00,11:00:00",
        ),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
