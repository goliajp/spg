//! 9.2.0 — a column of an enum is described with the enum's type OID, as
//! PostgreSQL 18.6 does, over the simple protocol, a portal's Describe and
//! a prepared statement's alike. SPG said `text`, and a driver that
//! decodes an enum into its own type checks that OID.

use crate::common;
use crate::e2e_from_item_describe_wire_v7410::{describe_and_run, pg_msg, server};
use std::io::Write;
use std::net::TcpStream;

/// A portal's Describe answered by the Sync after it, with no Execute:
/// the first column's type OID.
fn describe_portal_alone(s: &mut TcpStream, sql: &str) -> u32 {
    let mut out = Vec::new();
    let mut msg = |ty: u8, body: &[u8]| {
        out.push(ty);
        out.extend_from_slice(&(u32::try_from(body.len() + 4).unwrap()).to_be_bytes());
        out.extend_from_slice(body);
    };
    let mut p = vec![0u8];
    p.extend_from_slice(sql.as_bytes());
    p.extend_from_slice(&[0, 0, 0]);
    msg(b'P', &p);
    msg(b'B', &[0, 0, 0, 0, 0, 0, 0, 0]);
    msg(b'D', b"P\0");
    msg(b'S', &[]);
    s.write_all(&out).unwrap();
    let mut oid = None;
    loop {
        let (ty, body) = pg_msg(s);
        match ty {
            b'T' => {
                let end = 2 + body[2..].iter().position(|&b| b == 0).unwrap();
                let t = end + 1 + 6;
                oid = Some(u32::from_be_bytes(body[t..t + 4].try_into().unwrap()));
            }
            b'E' => panic!("{sql}: {}", String::from_utf8_lossy(&body)),
            b'Z' => return oid.expect("a RowDescription"),
            _ => {}
        }
    }
}

#[test]
fn an_enum_column_is_described_by_its_own_type() {
    let (raw, mut s) = server();
    let _guard = common::ChildGuard(raw);
    for sql in [
        "CREATE TYPE mood AS ENUM ('a', 'b')",
        "CREATE TABLE u (id int, m mood)",
        "INSERT INTO u VALUES (1, 'a')",
    ] {
        describe_and_run(&mut s, sql, &[]);
    }
    let oid: u32 = describe_and_run(&mut s, "SELECT 'mood'::regtype::oid::text", &[]).rows[0]
        .parse()
        .unwrap();
    let got = describe_and_run(&mut s, "SELECT m, id FROM u WHERE id = $1", &["1"]);
    assert_eq!(got.oids, [oid, 23]);
    assert_eq!(got.rows, ["a"]);
    let got = describe_and_run(&mut s, "UPDATE u SET m = 'b' WHERE id = 1 RETURNING m", &[]);
    assert_eq!(got.oids, [oid]);
    // the simple protocol's every route: a plain read, one with a scalar
    // subquery (also over no rows), one it materialises, a write's
    // RETURNING, and a statement of a script
    let simple = |s: &mut std::net::TcpStream, sql: &str| {
        crate::e2e_array_type_oids_v7400::column_type_oids(s, sql)
    };
    assert_eq!(simple(&mut s, "SELECT m FROM u"), [oid]);
    assert_eq!(simple(&mut s, "SELECT m, (SELECT 1) FROM u"), [oid, 23]);
    assert_eq!(
        simple(&mut s, "SELECT m, (SELECT 1) FROM u WHERE id = 0"),
        [oid, 23]
    );
    assert_eq!(
        simple(&mut s, "SELECT m FROM u WHERE id IN (SELECT 1)"),
        [oid]
    );
    assert_eq!(simple(&mut s, "UPDATE u SET m = 'a' RETURNING m"), [oid]);
    assert_eq!(simple(&mut s, "SELECT 1; SELECT m FROM u"), [23, oid]);
    // a portal's Describe with no Execute after it
    assert_eq!(describe_portal_alone(&mut s, "SELECT m FROM u"), oid);
    // a prepared statement's Describe
    assert_eq!(
        crate::e2e_declared_types_binary_900::describe_oid(&mut s, "SELECT m FROM u"),
        oid
    );
}
