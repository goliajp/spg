//! 9.2.0 — the native protocol words an error as pgwire does. It sent the
//! engine's own rendering, class prefix and all (`unsupported: …`,
//! `eval: division by zero`), where pgwire sends PostgreSQL's sentence.

use crate::common;
use crate::e2e_copy_903::{open, run};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use spg_wire::{Frame, FrameError, Op, build_query, decode, encode, parse_error_response};

fn native_error(s: &mut TcpStream, sql: &str) -> String {
    let mut out = Vec::new();
    encode(&build_query(sql), &mut out).unwrap();
    s.write_all(&out).unwrap();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    let frame: Frame = loop {
        match decode(&buf) {
            Ok((frame, _)) => break frame,
            Err(FrameError::ShortHeader | FrameError::ShortPayload) => {
                let n = s.read(&mut chunk).unwrap();
                assert!(n > 0, "closed");
                buf.extend_from_slice(&chunk[..n]);
            }
            Err(e) => panic!("{e}"),
        }
    };
    assert_eq!(frame.op, Op::ErrorResponse, "{sql}");
    parse_error_response(&frame).unwrap().to_string()
}

#[test]
fn the_native_protocol_words_an_error_as_pgwire_does() {
    let dir = common::tmp_base().join(format!("spg-e2e-native-errors-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut pg = open(addrs.pgwire.as_ref().unwrap());
    let mut native = common::connect_to(&addrs.native);
    native
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    assert!(run(&mut pg, "CREATE TABLE t (a int)", "").error.is_none());
    for sql in [
        "SELECT 1/0",
        "SELECT nosuch FROM t",
        "CREATE TABLE t (a int)",
        "SELECT * FROM nowhere",
    ] {
        let wire = run(&mut pg, sql, "").error.expect(sql);
        let (_, want) = wire.split_once(": ").expect(sql);
        assert_eq!(native_error(&mut native, sql), want, "{sql}");
    }
}
