//! 9.2.0 — arrays of range and multirange types, built-in or declared, as
//! PostgreSQL 18.6 keeps them: written, read back, taken apart, named and
//! listed, and on the wire as their own array types. Expected values are
//! PostgreSQL 18.6's.

use std::fmt::Write as _;

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_pg_extended::{
    read_until_ready, send_bind_binary_results, send_execute, send_msg, send_parse, send_sync,
};
use crate::e2e_table_locks_920::{ok, unique_dir};

/// Arrays of the built-in range and multirange types.
#[test]
fn a_built_in_range_array() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "create table ra (a int4range[], b nummultirange[], c daterange[], d tstzrange[])",
                "",
            ),
            (
                "insert into ra values ('{\"[1,2)\",\"[3,4]\"}', '{\"{[1,2),[5,6)}\",\"{}\"}', '{\"[2020-01-01,2020-02-01)\",empty}', '{\"[\\\"2020-01-01 00:00:00+00\\\",)\"}')",
                "",
            ),
            (
                "select a, b, c, d from ra",
                "{\"[1,2)\",\"[3,5)\"}|{\"{[1,2),[5,6)}\",\"{}\"}|{\"[2020-01-01,2020-02-01)\",empty}|{\"[\\\"2020-01-01 00:00:00+00\\\",)\"}",
            ),
            (
                "select pg_typeof(a), pg_typeof(b), pg_typeof(a[1]), a[2], b[1], array_length(a, 1), cardinality(c) from ra",
                "int4range[]|nummultirange[]|int4range|[3,5)|{[1,2),[5,6)}|2|2",
            ),
            (
                "select '{\"[1,2)\"}'::int4range[], pg_typeof('{\"[1,2)\"}'::int4range[]), array['[1,2)'::int4range, '[5,6)']",
                "{\"[1,2)\"}|int4range[]|{\"[1,2)\",\"[5,6)\"}",
            ),
            ("select unnest(a) from ra", "[1,2)\n[3,5)"),
            (
                "select attname, atttypid::regtype, attndims from pg_attribute where attrelid = 'ra'::regclass and attnum > 0 order by attnum",
                "a|int4range[]|1\nb|nummultirange[]|1\nc|daterange[]|1\nd|tstzrange[]|1",
            ),
            (
                "select a = '{\"[1,2)\",\"[3,5)\"}'::int4range[] from ra",
                "t",
            ),
            (
                "select column_name, data_type, udt_name from information_schema.columns where table_name = 'ra' order by ordinal_position",
                "a|ARRAY|_int4range\nb|ARRAY|_nummultirange\nc|ARRAY|_daterange\nd|ARRAY|_tstzrange",
            ),
        ],
    );
}

/// Arrays of a declared range type and its multirange.
#[test]
fn a_declared_range_array() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create type floatrange as range (subtype = float8)", ""),
            ("create table ua (a floatrange[], m floatmultirange[])", ""),
            (
                "insert into ua values ('{\"[1,2)\",\"[3,4]\"}', '{\"{[1,2)}\"}')",
                "",
            ),
            (
                "select a, m, pg_typeof(a), pg_typeof(m), pg_typeof(a[1]), a[2] from ua",
                "{\"[1,2)\",\"[3,4]\"}|{\"{[1,2)}\"}|floatrange[]|floatmultirange[]|floatrange|[3,4]",
            ),
            (
                "select '{\"[1,2)\"}'::floatrange[], pg_typeof('{\"[1,2)\"}'::floatrange[])",
                "{\"[1,2)\"}|floatrange[]",
            ),
            (
                "select attname, atttypid::regtype, attndims from pg_attribute where attrelid = 'ua'::regclass and attnum > 0 order by attnum",
                "a|floatrange[]|1\nm|floatmultirange[]|1",
            ),
            (
                "select column_name, data_type, udt_name from information_schema.columns where table_name = 'ua' order by ordinal_position",
                "a|ARRAY|_floatrange\nm|ARRAY|_floatmultirange",
            ),
            ("select unnest(a) from ua", "[1,2)\n[3,4]"),
        ],
    );
}

/// A client is told each array's own type, and the binary format is
/// PostgreSQL's `array_send` of each element's `range_send`.
#[test]
fn a_range_array_on_the_wire() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "create type floatrange as range (subtype = float8)");
    let typed = ok(&mut s, "select 'floatrange[]'::regtype::oid");
    let oids = crate::e2e_array_type_oids_v7400::column_type_oids(
        &mut s,
        "select '{}'::int4range[], '{}'::nummultirange[], '{}'::floatrange[]",
    );
    assert_eq!(oids[..2], [3905, 6151]);
    assert_eq!([oids[2].to_string()], typed.as_slice());
    // a column of the array type, as the cast to it
    ok(&mut s, "create table ua (a floatrange[])");
    let column = crate::e2e_array_type_oids_v7400::column_type_oids(&mut s, "select a from ua");
    assert_eq!([column[0].to_string()], typed.as_slice());
    send_parse(
        &mut s,
        "",
        "select '{\"[1,2)\",empty}'::int4range[], '{\"{[1,2)}\"}'::nummultirange[]",
    );
    send_bind_binary_results(&mut s, "", "");
    send_execute(&mut s, "");
    send_sync(&mut s);
    let msgs = read_until_ready(&mut s);
    let row = &msgs.iter().find(|m| m.ty == b'D').expect("a row").body;
    let mut cells = Vec::new();
    let mut at = 2;
    for _ in 0..u16::from_be_bytes([row[0], row[1]]) {
        let len = i32::from_be_bytes(row[at..at + 4].try_into().unwrap()) as usize;
        let hex = row[at + 4..at + 4 + len]
            .iter()
            .fold(String::new(), |mut h, b| {
                let _ = write!(h, "{b:02x}");
                h
            });
        cells.push(hex);
        at += 4 + len;
    }
    assert_eq!(
        cells,
        [
            "000000010000000000000f4000000002000000010000001102000000040000000100000004000000020000000101",
            "0000000100000000000011b4000000010000000100000025000000010000001d020000000a000100000000000000010000000a00010000000000000002",
        ]
    );
}

/// A table of range arrays reads back after a restart.
#[test]
fn a_range_array_survives_a_restart() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let guard = crate::common::ChildGuard(child);
    for sql in [
        "create type floatrange as range (subtype = float8)",
        "create table ra (a int4range[], u floatrange[], m floatmultirange[])",
        "insert into ra values ('{\"[1,2)\"}', '{\"[1.5,2]\"}', '{\"{[1,2)}\"}')",
        "checkpoint",
    ] {
        ok(&mut s, sql);
    }
    drop(guard);
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[(
            "select a, u, m, pg_typeof(a), pg_typeof(u), pg_typeof(m) from ra",
            "{\"[1,2)\"}|{\"[1.5,2]\"}|{\"{[1,2)}\"}|int4range[]|floatrange[]|floatmultirange[]",
        )],
    );
}

/// The type oids a prepared statement's Describe tells, as a driver reads them.
pub(crate) fn described_oids(s: &mut std::net::TcpStream, sql: &str) -> Vec<u32> {
    send_parse(s, "", sql);
    send_msg(s, b'D', b"S\0");
    send_sync(s);
    let msgs = read_until_ready(s);
    let row = &msgs
        .iter()
        .find(|m| m.ty == b'T')
        .expect("a row description")
        .body;
    let mut at = 2;
    let mut oids = Vec::new();
    for _ in 0..u16::from_be_bytes([row[0], row[1]]) {
        at += row[at..].iter().position(|b| *b == 0).expect("a name") + 1;
        oids.push(u32::from_be_bytes(row[at + 6..at + 10].try_into().unwrap()));
        at += 18;
    }
    oids
}

/// A prepared statement is described with each column's own type: the range
/// type, its multirange and their arrays, as for a query sent whole.
#[test]
fn a_prepared_statement_describes_its_range_columns() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "create type floatrange as range (subtype = float8)");
    ok(
        &mut s,
        "create table ua (r floatrange, m floatmultirange, a floatrange[])",
    );
    let typed = ok(
        &mut s,
        "select 'floatrange'::regtype::oid, 'floatmultirange'::regtype::oid, 'floatrange[]'::regtype::oid",
    );
    let shown: Vec<String> = described_oids(&mut s, "select r, m, a from ua")
        .iter()
        .map(u32::to_string)
        .collect();
    assert_eq!([shown.join("|")], typed.as_slice());
}
