//! 9.2.0 — the protocol's fastpath function call, as PostgreSQL 18.6
//! answers it. libpq's large-object interface makes it, and pg_dump reads
//! and writes large objects through that; SPG answered every call with
//! "unknown frontend message type", so a dump of a database holding a
//! large object stopped, and the large-object functions were missing from
//! `pg_proc`, where libpq looks their numbers up. A call names a function
//! by OID, with its arguments as Bind carries them, and gets its one value
//! back. A large-object descriptor lives as long as its transaction, so
//! each transaction numbers them from 0 again, a COMMIT that logs its rows
//! after the fact too.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{PgMessage, read_until_ready, send_msg};
use crate::e2e_table_locks_920::{ok, unique_dir};
use std::net::TcpStream;

/// Call function `oid` with `(format, value)` arguments, `None` a NULL;
/// the answer's messages up to ReadyForQuery.
fn call(s: &mut TcpStream, oid: u32, args: &[(u16, Option<&[u8]>)], result: u16) -> Vec<PgMessage> {
    let mut body = oid.to_be_bytes().to_vec();
    body.extend_from_slice(&u16::try_from(args.len()).unwrap().to_be_bytes());
    for (format, _) in args {
        body.extend_from_slice(&format.to_be_bytes());
    }
    body.extend_from_slice(&u16::try_from(args.len()).unwrap().to_be_bytes());
    for (_, value) in args {
        match value {
            Some(v) => {
                body.extend_from_slice(&i32::try_from(v.len()).unwrap().to_be_bytes());
                body.extend_from_slice(v);
            }
            None => body.extend_from_slice(&(-1i32).to_be_bytes()),
        }
    }
    body.extend_from_slice(&result.to_be_bytes());
    send_msg(s, b'F', &body);
    read_until_ready(s)
}

/// The value a FunctionCallResponse carries, `None` for a NULL, and the
/// transaction status that follows it.
fn value(msgs: &[PgMessage]) -> (Option<Vec<u8>>, u8) {
    let v = msgs
        .iter()
        .find(|m| m.ty == b'V')
        .expect("a FunctionCallResponse");
    let n = i32::from_be_bytes(v.body[..4].try_into().unwrap());
    let got = usize::try_from(n).ok().map(|n| v.body[4..4 + n].to_vec());
    (got, msgs.last().unwrap().body[0])
}

/// The SQLSTATE and message of the error among `msgs`.
fn error(msgs: &[PgMessage]) -> (String, String) {
    let e = msgs
        .iter()
        .find(|m| m.ty == b'E')
        .expect("an ErrorResponse");
    let field = |c: u8| {
        let f = e
            .body
            .split(|b| *b == 0)
            .find(|f| f.first() == Some(&c))
            .unwrap();
        String::from_utf8(f[1..].to_vec()).unwrap()
    };
    (field(b'C'), field(b'M'))
}

const LO_OPEN: u32 = 952;
const LO_CLOSE: u32 = 953;
const LOREAD: u32 = 954;
const LOWRITE: u32 = 955;
const LO_LSEEK: u32 = 956;
const LO_UNLINK: u32 = 964;

#[test]
fn a_fastpath_call_reads_and_writes_large_objects() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    assert_eq!(one(&mut s, "SELECT lo_create(4242)"), "4242");
    let int = |n: i32| n.to_be_bytes().to_vec();
    ok(&mut s, "BEGIN");
    let opened = call(
        &mut s,
        LO_OPEN,
        &[(1, Some(&4242u32.to_be_bytes())), (1, Some(&int(0x20000)))],
        1,
    );
    assert_eq!(value(&opened), (Some(int(0)), b'T'));
    let wrote = call(&mut s, LOWRITE, &[(1, Some(&int(0))), (1, Some(b"abc"))], 1);
    assert_eq!(value(&wrote), (Some(int(3)), b'T'));
    let seek = call(
        &mut s,
        LO_LSEEK,
        &[(1, Some(&int(0))), (1, Some(&int(0))), (1, Some(&int(0)))],
        1,
    );
    assert_eq!(value(&seek), (Some(int(0)), b'T'));
    let read = call(
        &mut s,
        LOREAD,
        &[(1, Some(&int(0))), (1, Some(&int(10)))],
        1,
    );
    assert_eq!(value(&read), (Some(b"abc".to_vec()), b'T'));
    assert_eq!(
        value(&call(&mut s, LO_CLOSE, &[(1, Some(&int(0)))], 1)),
        (Some(int(0)), b'T')
    );
    ok(&mut s, "COMMIT");
    assert_eq!(one(&mut s, "SELECT lo_get(4242)"), "\\x616263");
    // the next transaction's first descriptor is 0 again
    ok(&mut s, "BEGIN");
    let again = call(
        &mut s,
        LO_OPEN,
        &[(1, Some(&4242u32.to_be_bytes())), (1, Some(&int(0x40000)))],
        1,
    );
    assert_eq!(value(&again), (Some(int(0)), b'T'));
    ok(&mut s, "COMMIT");
    // a transaction that only read commits by another road, and still ends
    // its descriptors
    ok(&mut s, "BEGIN");
    let read_only_after = call(
        &mut s,
        LO_OPEN,
        &[(1, Some(&4242u32.to_be_bytes())), (1, Some(&int(0x40000)))],
        1,
    );
    assert_eq!(value(&read_only_after), (Some(int(0)), b'T'));
    ok(&mut s, "COMMIT");
    // text arguments and a text result; a missing object is an error
    let unlinked = call(&mut s, LO_UNLINK, &[(0, Some(b"4242"))], 0);
    assert_eq!(value(&unlinked), (Some(b"1".to_vec()), b'I'));
    let gone = call(&mut s, LO_UNLINK, &[(0, Some(b"4242"))], 0);
    assert_eq!(
        error(&gone),
        ("42704".into(), "large object 4242 does not exist".into())
    );
    let _ = child.kill();
}

#[test]
fn a_fastpath_call_names_any_function() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let missing = call(&mut s, 99_999_999, &[], 1);
    assert_eq!(
        error(&missing),
        (
            "42883".into(),
            "function with OID 99999999 does not exist".into()
        )
    );
    assert_eq!(missing.last().unwrap().body[0], b'I');
    ok(
        &mut s,
        "CREATE FUNCTION add1(int) RETURNS int LANGUAGE sql AS 'SELECT $1 + 1'",
    );
    let oid: u32 = one(&mut s, "SELECT 'add1'::regproc::oid").parse().unwrap();
    assert_eq!(
        value(&call(&mut s, oid, &[(0, Some(b"41"))], 0)),
        (Some(b"42".to_vec()), b'I')
    );
    assert_eq!(value(&call(&mut s, oid, &[(0, None)], 0)), (None, b'I'));
    let _ = child.kill();
}
