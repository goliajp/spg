//! 9.2.0 — an integer a MySQL expression computes is of the type and length
//! MySQL 9.7 derives from its operands: `i + 0` one digit longer than `i`,
//! `i * i` as long as both, COALESCE, IF, CASE and NULLIF of the narrowest
//! type their values fit (TINYINT for two TINYINTs, SMALLINT for a TINYINT
//! UNSIGNED beside a TINYINT), `sign`, `floor` of an integer and `count` a
//! BIGINT of 21, `year(d)` a YEAR. SPG declared every one a BIGINT of
//! length 20, `sign(i)` and `floor(i)` a DOUBLE and `year(d)` a BIGINT, and
//! flagged a lone `count(*)` not BINARY.

use crate::e2e_mysqlwire_binary_int_920::raw_row;
use crate::e2e_mysqlwire_column_meta_920::{defs, parse_def};
use crate::e2e_mysqlwire_query::{
    auth_open_mode_with_db, exec_ok, query_rows, read_columns_eof, read_packet, spawn,
};
use crate::e2e_mysqlwire_stmt::{send_prepare, write_packet};

const TABLE: &str = "create table t (ti tinyint not null, tu tinyint unsigned not null, \
     mi mediumint not null, i int not null, iu int unsigned not null, b bigint not null, \
     bu bigint unsigned not null, d date not null, s varchar(10) not null)";
const ROW: &str = "insert into t values (-1, 255, -8388608, 7, 7, 7, 7, '2020-01-01', 'a')";

fn shown(sql: &str) -> Vec<String> {
    shown_in(&[TABLE, ROW], sql)
}

/// Each column's type and length, `U` marking UNSIGNED, `Z` ZEROFILL and `.n` decimals.
pub(crate) fn shown_in(setup: &[&str], sql: &str) -> Vec<String> {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "il");
    for q in setup {
        exec_ok(&mut s, q);
    }
    defs(&mut s, sql)
        .into_iter()
        .map(|(_, _, len, ty, flags, decimals)| {
            let u = if flags & 0x20 != 0 { "U" } else { "" };
            let z = if flags & 0x40 != 0 { "Z" } else { "" };
            let d = if decimals > 0 {
                format!(".{decimals}")
            } else {
                String::new()
            };
            format!("{ty}:{len}{u}{z}{d}")
        })
        .collect()
}

#[test]
fn arithmetic_is_as_long_as_its_operands_make_it() {
    assert_eq!(
        shown(
            "select ti + 0, i + 0, iu + 0, b + 0, i * i, i * 2, -iu, abs(iu), i div 2, \
             i % b, (i + 0) + 0, 12345678901, year(d) + 0, +ti, i & 1, mod(i, 2), \
             extract(year from d), ti % 2 from t"
        ),
        [
            "8:5", "8:12", "8:11U", "8:21", "8:21", "8:12", "8:11", "8:10U", "8:11", "8:20",
            "8:13", "8:12", "8:5U", "1:4", "8:21U", "8:11", "8:5", "8:4"
        ]
    );
}

#[test]
fn coalesce_and_case_take_the_type_their_values_fit() {
    assert_eq!(
        shown(
            "select i, coalesce(ti, ti), coalesce(tu, ti), coalesce(i, iu), coalesce(iu, iu), \
             coalesce(b, bu), if(i > 0, ti, null), ifnull(mi, mi), nullif(ti, 1), \
             case when i > 0 then i else ti end, greatest(i, ti) from t"
        ),
        [
            "3:11", "1:4", "2:4", "8:11", "3:10U", "246:21", "1:4", "9:9", "1:4", "3:11", "3:11"
        ]
    );
}

#[test]
fn a_function_has_its_own_integer_type() {
    assert_eq!(
        shown(
            "select sign(i), floor(i), round(i, 1), length(s), month(d), crc32(s), \
             cast(ti as unsigned), ~i, year(d), ascii(s), dayofweek(d), datediff(d, d), \
             to_days(d), unix_timestamp(d), bit_count(i), ord(s) from t"
        ),
        [
            "8:21", "8:21", "8:21", "8:11", "8:3", "8:10U", "8:21U", "8:21U", "13:4U", "8:4",
            "8:2", "8:9", "8:8", "8:21", "8:21", "8:21"
        ]
    );
    for sql in [
        "select count(*) from t",
        "select count(*) from t where i > 0",
    ] {
        let (_guard, addr) = spawn();
        let mut s = auth_open_mode_with_db(&addr, "il");
        exec_ok(&mut s, TABLE);
        let count = &defs(&mut s, sql)[0];
        assert_eq!((count.2, count.4 & 0x80), (21, 0x80), "{sql}");
    }
}

/// A prepared statement's row sends each at its declared width.
#[test]
fn a_computed_integer_is_sent_at_its_width() {
    assert_eq!(
        raw_row(
            &[TABLE, ROW],
            "select sign(i), floor(i), coalesce(ti, ti), coalesce(tu, ti), ifnull(mi, mi), \
             year(d), round(i, 1) from t"
        ),
        [
            (0x08, 1_i64.to_le_bytes().to_vec()),
            (0x08, 7_i64.to_le_bytes().to_vec()),
            (0x01, vec![0xff]),
            (0x02, 255_i16.to_le_bytes().to_vec()),
            (0x09, (-8_388_608_i32).to_le_bytes().to_vec()),
            (0x0d, 2020_u16.to_le_bytes().to_vec()),
            (0x08, 7_i64.to_le_bytes().to_vec()),
        ]
    );
}

/// MySQL's ROUND and TRUNCATE of an integer or a DECIMAL add no decimals to
/// it: `round(i, 1)` is 7 and `truncate(x, 4)` of a DECIMAL(5,2) 1.50.
/// SPG padded to the scale asked for (7.0, 1.5000), as PostgreSQL does.
#[test]
fn round_and_truncate_add_no_decimals() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "il");
    for q in [
        TABLE,
        ROW,
        "create table x (dc decimal(5,2))",
        "insert into x values (1.5)",
    ] {
        exec_ok(&mut s, q);
    }
    let rows = query_rows(
        &mut s,
        "select round(i, 1), truncate(i, 2), round(dc, 3), truncate(dc, 4), round(1.5, 3), \
         round(dc, 1), round(15, -1) from t, x",
    );
    let got: Vec<String> = rows[0].iter().map(|v| v.clone().unwrap()).collect();
    assert_eq!(got, ["7", "7", "1.50", "1.50", "1.5", "1.5", "20"]);
}

#[test]
fn e2e_mysql_round_unsigned_year_decimals_920_round() {
    let mut row = 17_u64.to_le_bytes().to_vec();
    row.extend_from_slice(&17_u64.to_le_bytes());
    row.extend_from_slice(&20_u64.to_le_bytes());
    row.extend_from_slice(&(-17_i64).to_le_bytes());
    row.extend_from_slice(b"\x031.3");
    row.extend_from_slice(&17_u32.to_le_bytes());
    assert_expression_metadata(
        "select round(u, 1), round(u), round(u, -1), round(i, 1), round(d, 1), u from metadata",
        &[
            (0x08, 21, 0x20, 0),
            (0x08, 21, 0x20, 0),
            (0x08, 21, 0x20, 0),
            (0x08, 21, 0, 0),
            (0xf6, 7, 0, 1),
            (0x03, 10, 0x20, 0),
        ],
        &row,
    );
}

#[test]
fn e2e_mysql_round_unsigned_year_decimals_920_year() {
    let mut row = 2023_u16.to_le_bytes().to_vec();
    row.extend_from_slice(&2024_u16.to_le_bytes());
    assert_expression_metadata(
        "select year(ts), y from metadata",
        &[(0x0d, 4, 0x20, 0), (0x0d, 4, 0x60, 0)],
        &row,
    );
}

fn assert_expression_metadata(sql: &str, want: &[(u8, u32, u16, u8)], row: &[u8]) {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "il");
    exec_ok(
        &mut s,
        "create table metadata (u int unsigned not null, i int not null, ts timestamp(3), y year, d decimal(5,2))",
    );
    exec_ok(
        &mut s,
        "insert into metadata values (17, -17, '2023-01-02 03:04:05.125', 2024, 1.25)",
    );

    let shape = |(_, _, len, ty, flags, decimals)| (ty, len, flags & 0x60, decimals);
    let text: Vec<_> = defs(&mut s, sql).into_iter().map(shape).collect();
    assert_eq!(text, want, "COM_QUERY: {sql}");

    send_prepare(&mut s, sql);
    let (_, ok) = read_packet(&mut s);
    assert_eq!(ok[0], 0, "{ok:?}");
    let id = &ok[1..5];
    let columns = u16::from_le_bytes(ok[5..7].try_into().unwrap());
    assert_eq!(usize::from(columns), want.len());
    assert_eq!(&ok[7..9], &[0, 0]);
    let read_defs = |s: &mut _| -> Vec<_> {
        (0..columns)
            .map(|_| shape(parse_def(&read_packet(s).1)))
            .collect()
    };
    assert_eq!(read_defs(&mut s), want, "COM_STMT_PREPARE: {sql}");
    read_columns_eof(&mut s);

    let mut execute = vec![0x17];
    execute.extend_from_slice(id);
    execute.push(0);
    execute.extend_from_slice(&1u32.to_le_bytes());
    write_packet(&mut s, 0, &execute);
    assert_eq!(read_packet(&mut s).1, [u8::try_from(columns).unwrap()]);
    assert_eq!(read_defs(&mut s), want, "COM_STMT_EXECUTE: {sql}");
    read_columns_eof(&mut s);
    let (_, actual_row) = read_packet(&mut s);
    assert_eq!(&actual_row[..2], &[0, 0]);
    assert_eq!(&actual_row[2..], row, "binary row: {sql}");
    read_columns_eof(&mut s);
}
