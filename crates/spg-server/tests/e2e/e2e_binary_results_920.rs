//! 9.2.0 — results in the binary format, as PostgreSQL 18.6's send
//! functions write them. SPG refused a binary result column of inet, cidr,
//! macaddr, macaddr8, bit, varbit, "char", timetz, pg_lsn, money, the
//! geometric and text-search types, and arrays of real, time, timetz, xml,
//! inet, money, cidr, macaddr, name, "char" and two dimensions, with
//! `binary result format not implemented`; an empty array went out with
//! one dimension of length 0 where PostgreSQL writes no dimension; an
//! oid array went out as bigints. The arrays of the geometric types,
//! pg_lsn, xid, cid, tid, tsvector and tsquery go out as theirs.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{read_until_ready, send_msg};
use crate::e2e_table_locks_920::{ok, unique_dir};
use std::fmt::Write as _;
use std::net::TcpStream;

/// Each query, the type oid of its one column and the value's bytes, from PostgreSQL 18.6;
/// SPG sends pgvector's and hstore's arrays as text[], whose elements are their text.
const CASES: &str = include_str!("binary_results_920.txt");

/// The column type oids and each row's values in hex, every column asked for in binary.
fn binary(s: &mut TcpStream, sql: &str) -> String {
    let mut parse = format!("\0{sql}\0").into_bytes();
    parse.extend_from_slice(&0u16.to_be_bytes());
    send_msg(s, b'P', &parse);
    let mut bind = b"\0\0".to_vec();
    for n in [0u16, 0, 1, 1] {
        bind.extend_from_slice(&n.to_be_bytes());
    }
    send_msg(s, b'B', &bind);
    send_msg(s, b'D', b"P\0");
    send_msg(s, b'E', &[0, 0, 0, 0, 0]);
    send_msg(s, b'S', &[]);
    let mut out = String::new();
    for m in read_until_ready(s) {
        let b = &m.body;
        let n = || usize::from(u16::from_be_bytes([b[0], b[1]]));
        let mut p = 2;
        match m.ty {
            b'T' => {
                let mut oids = Vec::new();
                for _ in 0..n() {
                    p += b[p..].iter().position(|&c| c == 0).unwrap() + 1;
                    oids.push(u32::from_be_bytes(b[p + 6..p + 10].try_into().unwrap()));
                    p += 18;
                }
                let oids: Vec<String> = oids.iter().map(u32::to_string).collect();
                out.push_str(&oids.join(","));
            }
            b'D' => {
                for _ in 0..n() {
                    let len = i32::from_be_bytes(b[p..p + 4].try_into().unwrap());
                    p += 4;
                    out.push(' ');
                    let Ok(len) = usize::try_from(len) else {
                        out.push_str("NULL");
                        continue;
                    };
                    for c in &b[p..p + len] {
                        write!(out, "{c:02x}").unwrap();
                    }
                    p += len;
                }
            }
            b'E' => out.push_str(&String::from_utf8_lossy(b)),
            _ => {}
        }
    }
    out
}

#[test]
fn every_type_goes_out_in_binary_as_postgres_sends_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let mut wrong = Vec::new();
    for line in CASES.lines().filter(|l| !l.is_empty()) {
        // the query may hold " | " itself
        let mut parts = line.rsplitn(3, " | ");
        let (bytes, oid, sql) = (
            parts.next().unwrap(),
            parts.next().unwrap(),
            parts.next().unwrap(),
        );
        let want = format!("{oid} {bytes}");
        let got = binary(&mut s, sql);
        if got != want {
            wrong.push(format!("{sql}\n  want {want}\n  got  {got}"));
        }
    }
    let _ = child.kill();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn stored_columns_go_out_in_binary_before_and_after_a_restart() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    ok(
        &mut s,
        "CREATE TABLE bin_t (a cidr[], b inet, c macaddr[], d bit(3)[], e name[], \
         f timetz, g point, h tsvector, i int[])",
    );
    ok(
        &mut s,
        "INSERT INTO bin_t VALUES ('{10.0.0.0/8,NULL}', '10.1.2.3/8', '{}', '{101,010}', \
         '{ab}', '12:34:56.5+09', '(1,2)', 'a:1A b', '{{1,2},{3,4}}')",
    );
    let want = "651,869,1040,1561,1003,1266,600,3614,1007 \
        00000001000000010000028a000000020000000100000008020801040a000000ffffffff \
        020800040a010203 00000000000000000000033d \
        00000001000000000000061800000002000000010000000500000003a0000000050000000340 \
        0000000100000000000000130000000100000001000000026162 0000000a8be1bd20ffff8170 \
        3ff00000000000004000000000000000 0000000261000001c00162000000 \
        000000020000000000000017000000020000000100000002000000010000000400000001\
        000000040000000200000004000000030000000400000004";
    let sql = "SELECT a, b, c, d, e, f, g, h, i FROM bin_t";
    assert_eq!(binary(&mut s, sql), want);
    let child = crate::e2e_drop_column_920::across_restarts(&dir, child, |s| {
        assert_eq!(binary(s, sql), want);
    });
    let mut child = child;
    let _ = child.kill();
}
