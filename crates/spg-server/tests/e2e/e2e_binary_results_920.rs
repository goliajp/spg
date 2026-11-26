//! 9.2.0 — results in the binary format, as PostgreSQL 18.6's send
//! functions write them. SPG refused a binary result column of inet, cidr,
//! macaddr, macaddr8, bit, varbit, "char", timetz, pg_lsn, money, the
//! geometric and text-search types, and arrays of real, time, timetz, xml,
//! inet, money, cidr, macaddr, name, "char" and two dimensions, with
//! `binary result format not implemented`; an empty array went out with
//! one dimension of length 0 where PostgreSQL writes no dimension.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{read_until_ready, send_msg};
use crate::e2e_table_locks_920::{ok, unique_dir};
use std::fmt::Write as _;
use std::net::TcpStream;

/// Each query, the type oid of its one column and the value's bytes, from PostgreSQL 18.6;
/// SPG sends pgvector's and hstore's arrays as text[], whose elements are their text.
const CASES: &str = r#"
select '{10.0.0.0/8,NULL}'::cidr[] | 651 | 00000001000000010000028a000000020000000100000008020801040a000000ffffffff
select '{08:00:2b:01:02:03}'::macaddr[] | 1040 | 00000001000000000000033d00000001000000010000000608002b010203
select '{08:00:2b:01:02:03:04:05}'::macaddr8[] | 775 | 00000001000000000000030600000001000000010000000808002b0102030405
select '{101,0}'::bit(3)[] | 1561 | 00000001000000000000061800000002000000010000000500000003a0000000050000000300
select '{101,0}'::varbit[] | 1563 | 00000001000000000000061a00000002000000010000000500000003a0000000050000000100
select '{ab,cd}'::name[] | 1003 | 0000000100000000000000130000000200000001000000026162000000026364
select '{a,b}'::"char"[] | 1002 | 000000010000000000000012000000020000000100000001610000000162
select '{"[1,3)",empty}'::int4range[] | 3905 | 000000010000000000000f4000000002000000010000001102000000040000000100000004000000030000000101
select '{"{[1,3),[5,7)}"}'::int4multirange[] | 6150 | 00000001000000000000116300000001000000010000002e00000002000000110200000004000000010000000400000003000000110200000004000000050000000400000007
select '{"[1.5,2]"}'::numrange[] | 3907 | 000000010000000000000f4200000001000000010000001f060000000c0002000000000001000113880000000a00010000000000000002
select '{"[2020-01-01,2020-02-01)"}'::daterange[] | 3913 | 000000010000000000000f48000000010000000100000011020000000400001c890000000400001ca8
select '{"[2020-01-01 00:00,2020-02-01 00:00)"}'::tsrange[] | 3909 | 000000010000000000000f44000000010000000100000019020000000800023e0786c26000000000080002407723d70000
select '{"[1,3)"}'::int8range[] | 3927 | 000000010000000000000f5600000001000000010000001902000000080000000000000001000000080000000000000003
select '[2:3]={10.0.0.0/8,10.1.0.0/16}'::cidr[] | 651 | 00000001000000000000028a000000020000000200000008020801040a00000000000008021001040a010000
select '{{ab,cd},{ef,gh}}'::name[] | 1003 | 00000002000000000000001300000002000000010000000200000001000000026162000000026364000000026566000000026768
select '10.0.0.0/8'::cidr | 650 | 020801040a000000
select '10.1.2.3/8'::inet | 869 | 020800040a010203
select '::1/128'::cidr | 650 | 0380011000000000000000000000000000000001
select '08:00:2b:01:02:03'::macaddr | 829 | 08002b010203
select '08:00:2b:01:02:03:04:05'::macaddr8 | 774 | 08002b0102030405
select B'101'::bit(3) | 1560 | 00000003a0
select B'101101101'::varbit | 1562 | 00000009b680
select 'ab'::name | 19 | 6162
select 'a'::"char" | 18 | 61
select ''::"char" | 18 | 00
select '{"",x}'::"char"[] | 1002 | 000000010000000000000012000000020000000100000001000000000178
select '{::1/128}'::cidr[] | 651 | 00000001000000000000028a0000000100000001000000140380011000000000000000000000000000000001
select '{}'::cidr[] | 651 | 00000000000000000000028a
select '{NULL}'::name[] | 1003 | 0000000100000001000000130000000100000001ffffffff
select '{}'::int[] | 1007 | 000000000000000000000017
select '{}'::text[] | 1009 | 000000000000000000000019
select array[]::uuid[] | 2951 | 000000000000000000000b86
select '{}'::numeric[] | 1231 | 0000000000000000000006a4
select '{{1,2},{3,4}}'::int[] | 1007 | 000000020000000000000017000000020000000100000002000000010000000400000001000000040000000200000004000000030000000400000004
select '[0:1]={a,b}'::text[] | 1009 | 000000010000000000000019000000020000000000000001610000000162
select ''::tsvector | 3614 | 00000000
select '!a'::tsquery | 3615 | 0000000202010100006100
select '::ffff:1.2.3.4/100'::inet | 869 | 0364001000000000000000000000ffff01020304
select '0.0.0.0/0'::cidr | 650 | 0200010400000000
select 'FFFFFFFF/FFFFFFFF'::pg_lsn | 3220 | ffffffffffffffff
select '[(1,2),(3,4)]'::path | 602 | 00000000023ff0000000000000400000000000000040080000000000004010000000000000
select '((0,0),(1,1))'::polygon | 604 | 00000002000000000000000000000000000000003ff00000000000003ff0000000000000
select B''::varbit | 1562 | 00000000
select '{{1,NULL},{3,4}}'::int[] | 1007 | 000000020000000100000017000000020000000100000002000000010000000400000001ffffffff00000004000000030000000400000004
select '[0:1][1:2]={{a,b},{c,d}}'::text[] | 1009 | 000000020000000000000019000000020000000000000002000000010000000161000000016200000001630000000164
select (array[1::int4])[1:0] | 1007 | 000000000000000000000017
select 1.5::float4 | 700 | 3fc00000
select array[1.5::float4] | 1021 | 0000000100000000000002bc0000000100000001000000043fc00000
select array[1.5::float4, null] | 1021 | 0000000100000001000002bc0000000200000001000000043fc00000ffffffff
select (array[1.5::float4])[1:0] | 1021 | 0000000000000000000002bc
select (array['x'::text])[1:0] | 1009 | 000000000000000000000019
select '12:34:56.5'::time | 1083 | 0000000a8be1bd20
select array['12:34:56.5'::time] | 1183 | 00000001000000000000043b0000000100000001000000080000000a8be1bd20
select array['12:34:56.5'::time, null] | 1183 | 00000001000000010000043b0000000200000001000000080000000a8be1bd20ffffffff
select (array['12:34:56.5'::time])[1:0] | 1183 | 00000000000000000000043b
select '12:34:56.5+09'::timetz | 1266 | 0000000a8be1bd20ffff8170
select array['12:34:56.5+09'::timetz] | 1270 | 0000000100000000000004f200000001000000010000000c0000000a8be1bd20ffff8170
select array['12:34:56.5+09'::timetz, null] | 1270 | 0000000100000001000004f200000002000000010000000c0000000a8be1bd20ffff8170ffffffff
select (array['12:34:56.5+09'::timetz])[1:0] | 1270 | 0000000000000000000004f2
select '2020-01-02 03:04:05'::timestamp | 1114 | 00023e1e36ef1340
select array['2020-01-02 03:04:05'::timestamp] | 1115 | 00000001000000000000045a00000001000000010000000800023e1e36ef1340
select array['2020-01-02 03:04:05'::timestamp, null] | 1115 | 00000001000000010000045a00000002000000010000000800023e1e36ef1340ffffffff
select (array['2020-01-02 03:04:05'::timestamp])[1:0] | 1115 | 00000000000000000000045a
select '2020-01-02 03:04:05+00'::timestamptz | 1184 | 00023e1e36ef1340
select array['2020-01-02 03:04:05+00'::timestamptz] | 1185 | 0000000100000000000004a000000001000000010000000800023e1e36ef1340
select array['2020-01-02 03:04:05+00'::timestamptz, null] | 1185 | 0000000100000001000004a000000002000000010000000800023e1e36ef1340ffffffff
select (array['2020-01-02 03:04:05+00'::timestamptz])[1:0] | 1185 | 0000000000000000000004a0
select '<a/>'::xml | 142 | 3c612f3e
select array['<a/>'::xml] | 143 | 00000001000000000000008e0000000100000001000000043c612f3e
select array['<a/>'::xml, null] | 143 | 00000001000000010000008e0000000200000001000000043c612f3effffffff
select (array['<a/>'::xml])[1:0] | 143 | 00000000000000000000008e
select array['10.1.2.3/8'::inet] | 1041 | 000000010000000000000365000000010000000100000008020800040a010203
select array['10.1.2.3/8'::inet, null] | 1041 | 000000010000000100000365000000020000000100000008020800040a010203ffffffff
select (array['10.1.2.3/8'::inet])[1:0] | 1041 | 000000000000000000000365
select '1/2A'::pg_lsn | 3220 | 000000010000002a
select 12.34::money | 790 | 00000000000004d2
select array[12.34::money] | 791 | 00000001000000000000031600000001000000010000000800000000000004d2
select array[12.34::money, null] | 791 | 00000001000000010000031600000002000000010000000800000000000004d2ffffffff
select (array[12.34::money])[1:0] | 791 | 000000000000000000000316
select '(1,2)'::point | 600 | 3ff00000000000004000000000000000
select '[(1,2),(3,4)]'::lseg | 601 | 3ff0000000000000400000000000000040080000000000004010000000000000
select '((1,2),(3,4))'::path | 602 | 01000000023ff0000000000000400000000000000040080000000000004010000000000000
select '(1,2),(3,4)'::box | 603 | 400800000000000040100000000000003ff00000000000004000000000000000
select '((1,2),(3,4),(5,0))'::polygon | 604 | 000000033ff000000000000040000000000000004008000000000000401000000000000040140000000000000000000000000000
select '{1,2,3}'::line | 628 | 3ff000000000000040000000000000004008000000000000
select '<(1,2),3>'::circle | 718 | 3ff000000000000040000000000000004008000000000000
select 'a b'::tsvector | 3614 | 000000026100000062000000
select 'a & b'::tsquery | 3615 | 00000003020201000062000100006100
select '{{1,2},{3,4}}'::int8[] | 1016 | 00000002000000000000001400000002000000010000000200000001000000080000000000000001000000080000000000000002000000080000000000000003000000080000000000000004
select '{{a,b},{c,d}}'::text[] | 1009 | 000000020000000000000019000000020000000100000002000000010000000161000000016200000001630000000164
select '{{t,f},{f,t}}'::bool[] | 1000 | 000000020000000000000010000000020000000100000002000000010000000101000000010000000001000000000101
select '{{1.5,2},{3,4}}'::float8[] | 1022 | 0000000200000000000002bd00000002000000010000000200000001000000083ff8000000000000000000084000000000000000000000084008000000000000000000084010000000000000
select '{"[1,2]"}'::vector[] | 1009 | 0000000100000000000000190000000100000001000000055b312c325d
select '{"a=>1"}'::hstore[] | 1009 | 0000000100000000000000190000000100000001000000082261223d3e223122
select 'a:*B & b'::tsquery | 3615 | 00000003020201000062000104016100
select 'a <3> b'::tsquery | 3615 | 000000030204000301000062000100006100
select 'a:AB | !b:*'::tsquery | 3615 | 00000004020302010100016200010c006100
"#;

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
