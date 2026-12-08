//! A RAISE message holding U+001F, the character SPG separated the object
//! fields a statement names (`USING TABLE = …`) from the text with. A
//! message `a<U+001F>sbody` was sent as `a` with a schema field `body`;
//! PostgreSQL 18.6 sends the text whole and only the fields USING names.

use crate::common;
use crate::e2e_error_position_900::{PgMessage, field, open, query};
use std::net::TcpStream;

fn server() -> (common::ChildGuard, TcpStream) {
    let dir = common::tmp_base().join(format!("spg-e2e-raiseus-{}", common::unique_nanos()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let guard = common::ChildGuard(raw);
    let s = open(addrs.pgwire.as_ref().unwrap());
    (guard, s)
}

/// The message and the `s t c d n` fields of the first `ty` message.
fn fields_of(msgs: &[PgMessage], ty: u8, sql: &str) -> [Option<String>; 6] {
    let m = msgs
        .iter()
        .find(|m| m.ty == ty)
        .unwrap_or_else(|| panic!("{sql}: no {}", char::from(ty)));
    (*b"Mstcdn").map(|c| field(&m.body, c))
}

fn some(s: &str) -> Option<String> {
    Some(s.to_string())
}

#[test]
fn a_unit_separator_in_a_raised_message_stays_in_the_message() {
    let (_guard, mut s) = server();
    let cases = [
        (
            "DO $$ BEGIN RAISE NOTICE 'a%sbody', chr(31); END $$",
            b'N',
            [some("a\u{1f}sbody"), None, None, None, None, None],
        ),
        (
            "DO $$ BEGIN RAISE NOTICE 'x%cy%nz', chr(31), chr(31); END $$",
            b'N',
            [some("x\u{1f}cy\u{1f}nz"), None, None, None, None, None],
        ),
        (
            "DO $$ BEGIN RAISE NOTICE '%', chr(31) || 'tonly'; END $$",
            b'N',
            [some("\u{1f}tonly"), None, None, None, None, None],
        ),
        (
            "DO $$ BEGIN RAISE NOTICE 'a%sbody', chr(31) USING TABLE = 'tt', SCHEMA = 'ss'; END $$",
            b'N',
            [
                some("a\u{1f}sbody"),
                some("ss"),
                some("tt"),
                None,
                None,
                None,
            ],
        ),
        (
            "DO $$ BEGIN RAISE EXCEPTION 'a%sbody', chr(31); END $$",
            b'E',
            [some("a\u{1f}sbody"), None, None, None, None, None],
        ),
        (
            "DO $$ BEGIN RAISE EXCEPTION 'a%dbody', chr(31) USING COLUMN = 'cc'; END $$",
            b'E',
            [some("a\u{1f}dbody"), None, None, some("cc"), None, None],
        ),
    ];
    for (sql, ty, want) in cases {
        assert_eq!(fields_of(&query(&mut s, sql), ty, sql), want, "{sql}");
    }
    // a handler reads the text whole too
    let sql = "DO $$ DECLARE m text; BEGIN RAISE EXCEPTION 'a%sbody', chr(31); \
               EXCEPTION WHEN OTHERS THEN GET STACKED DIAGNOSTICS m = MESSAGE_TEXT; \
               RAISE NOTICE '%', length(m); END $$";
    let got = fields_of(&query(&mut s, sql), b'N', sql);
    assert_eq!(got[0], some("7"), "{sql}");
}
