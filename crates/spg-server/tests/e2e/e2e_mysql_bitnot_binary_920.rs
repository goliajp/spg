use crate::e2e_mysqlwire_binary_int_920::raw_row;
use crate::e2e_mysqlwire_column_meta_920::defs;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok, query_rows, spawn};

const SETUP: &[&str] = &[
    "CREATE TABLE t (w BLOB, v VARBINARY(4), b BINARY(4), c VARCHAR(4))",
    "INSERT INTO t VALUES ('34', '34', '34', '34')",
];

#[test]
fn prepared_complement_returns_binary_strings_and_unsigned_integers() {
    assert_eq!(
        raw_row(SETUP, "SELECT ~w, ~v, ~b, ~c, ~x'3334', ~(~v) FROM t"),
        [
            (0xfd, vec![2, 0xcc, 0xcb]),
            (0xfd, vec![2, 0xcc, 0xcb]),
            (0xfd, vec![4, 0xcc, 0xcb, 0xff, 0xff]),
            (0x08, (!34_u64).to_le_bytes().to_vec()),
            (0x08, (!0x3334_u64).to_le_bytes().to_vec()),
            (0xfd, vec![2, 0x33, 0x34]),
        ],
    );
}

#[test]
fn hex_of_binary_complement_handles_null_and_empty_strings() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "bitnot");
    for sql in SETUP {
        exec_ok(&mut s, sql);
    }
    let types: Vec<_> = defs(&mut s, "SELECT ~w, ~v, ~b FROM t")
        .into_iter()
        .map(|(_, charset, len, ty, flags, _)| (charset, len, ty, flags & 0xb0))
        .collect();
    assert_eq!(
        types,
        [
            (63, 65_535, 0xfd, 0x80),
            (63, 4, 0xfd, 0x80),
            (63, 4, 0xfd, 0x80)
        ]
    );
    let rows = query_rows(
        &mut s,
        "SELECT HEX(~w), HEX(~v), HEX(~b), HEX(~c), HEX(~x'3334'), \
         HEX(~CAST('' AS BINARY)), HEX(~CAST(NULL AS BINARY)) FROM t",
    );
    assert_eq!(
        rows,
        [[
            "CCCB",
            "CCCB",
            "CCCBFFFF",
            "FFFFFFFFFFFFFFDD",
            "FFFFFFFFFFFFCCCB",
            ""
        ]
        .map(|s| Some(s.to_string()))
        .into_iter()
        .chain([None])
        .collect::<Vec<_>>()],
    );
}

#[test]
fn adjacent_complements_keep_mysql_types_on_both_protocols() {
    let setup = [
        "CREATE TABLE t (i INT, b VARBINARY(8))",
        "INSERT INTO t VALUES (42, X'00FF7E')",
    ];
    assert_eq!(
        raw_row(&setup, "SELECT ~~i, ~~b FROM t"),
        [
            (0x08, 42_u64.to_le_bytes().to_vec()),
            (0xfd, vec![3, 0x00, 0xff, 0x7e]),
        ],
    );
    let (_guard, addr) = spawn();
    let mut session = auth_open_mode_with_db(&addr, "bitnot");
    for sql in setup {
        exec_ok(&mut session, sql);
    }
    exec_ok(&mut session, "SET sql_mode = 'NO_BACKSLASH_ESCAPES'");
    assert_eq!(
        query_rows(&mut session, "SELECT ~~i, HEX(~~b), '~~' /* ~~ */ FROM t",),
        [["42", "00FF7E", "~~"].map(|value| Some(value.to_string()))],
    );
}
