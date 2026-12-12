//! 9.2.0 — LIMIT and OFFSET bound over the extended protocol: NULL means no
//! limit and no offset, a numeric rounds to the nearest integer, and a
//! negative value is refused with 2201W / 2201X. SPG refused NULL and
//! numeric and answered 42000 for a negative value. Expected answers are
//! PostgreSQL 18.6's, for statements prepared with the same declared types.

use crate::common::ChildGuard;
use crate::e2e_error_position_900::{field, open};
use crate::e2e_pg_extended::{cells, read_until_ready, send_msg};
use crate::e2e_table_locks_920::{spawn, unique_dir};
use std::net::TcpStream;

const SQL: &str = "SELECT g FROM generate_series(1, 4) g ORDER BY g LIMIT $1 OFFSET $2";

/// Parse `SQL` with both parameters declared as `oid`, bind `params` (None
/// is NULL) as text, execute and sync: the rows, or `CODE message`.
fn bound(s: &mut TcpStream, oid: u32, params: [Option<&str>; 2]) -> Result<Vec<String>, String> {
    let mut parse = b"\0".to_vec();
    parse.extend_from_slice(SQL.as_bytes());
    parse.push(0);
    parse.extend_from_slice(&2u16.to_be_bytes());
    for _ in 0..2 {
        parse.extend_from_slice(&oid.to_be_bytes());
    }
    send_msg(s, b'P', &parse);
    let mut bind = b"\0\0".to_vec();
    bind.extend_from_slice(&0u16.to_be_bytes());
    bind.extend_from_slice(&2u16.to_be_bytes());
    for p in params {
        match p {
            Some(v) => {
                bind.extend_from_slice(&i32::try_from(v.len()).unwrap().to_be_bytes());
                bind.extend_from_slice(v.as_bytes());
            }
            None => bind.extend_from_slice(&(-1i32).to_be_bytes()),
        }
    }
    bind.extend_from_slice(&0u16.to_be_bytes());
    send_msg(s, b'B', &bind);
    send_msg(s, b'E', b"\0\0\0\0\0");
    send_msg(s, b'S', &[]);
    let msgs = read_until_ready(s);
    if let Some(e) = msgs.iter().find(|m| m.ty == b'E') {
        let f = |c| field(&e.body, c).unwrap_or_default();
        return Err(format!("{} {}", f(b'C'), f(b'M')));
    }
    Ok(msgs
        .iter()
        .filter(|m| m.ty == b'D')
        .map(|m| String::from_utf8(cells(&m.body)[0].clone().unwrap()).unwrap())
        .collect())
}

#[test]
fn limit_and_offset_take_null_numeric_and_refuse_negative() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _child = ChildGuard(child);
    let mut s = open(&addr);
    let rows = |v: &[&str]| Ok(v.iter().map(|x| String::from(*x)).collect::<Vec<_>>());
    let (int4, numeric) = (23, 1700);
    assert_eq!(
        bound(&mut s, int4, [None, Some("1")]),
        rows(&["2", "3", "4"])
    );
    assert_eq!(bound(&mut s, int4, [Some("2"), None]), rows(&["1", "2"]));
    assert_eq!(
        bound(&mut s, int4, [Some("-1"), Some("0")]),
        Err(String::from("2201W LIMIT must not be negative"))
    );
    assert_eq!(
        bound(&mut s, int4, [Some("1"), Some("-1")]),
        Err(String::from("2201X OFFSET must not be negative"))
    );
    assert_eq!(
        bound(&mut s, numeric, [Some("2.4"), Some("0")]),
        rows(&["1", "2"])
    );
    assert_eq!(
        bound(&mut s, numeric, [Some("2.4"), Some("1.6")]),
        rows(&["3", "4"])
    );
}
