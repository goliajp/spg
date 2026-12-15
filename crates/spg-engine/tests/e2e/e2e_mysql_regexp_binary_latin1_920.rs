//! 9.2.0 — regexp_substr and regexp_replace run in binary read a character
//! string's characters and a binary string's bytes as latin1, which in
//! MySQL is Windows-1252, and give each character back as its latin1 byte:
//! `€` is 0x80 and `Ÿ` 0x9f, a character latin1 does not hold is `?`, and
//! a byte 0x80 of the pattern matches `€`. SPG read and gave the bytes as
//! ISO-8859-1, so `€` came back `?`. Expected answers are MySQL 9.7.4's.

use spg_engine::{Engine, QueryResult};

#[test]
fn a_binary_regexp_reads_and_gives_latin1_as_windows_1252() {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "SET NAMES utf8mb4 COLLATE utf8mb4_0900_ai_ci",
        "CREATE TABLE t (id int, v varchar(9), bl blob)",
        "INSERT INTO t VALUES (1, 'é', '.'), (2, '€Ÿ\u{81}ā', '.+'), (3, 'a€b', 0x80)",
        "CREATE TABLE c AS SELECT id, regexp_substr(v, bl) s, regexp_replace(v, bl, 'X') r FROM t",
    ] {
        e.execute(sql).unwrap();
    }
    let rows = |e: &mut Engine, sql: &str| match e.execute(sql).unwrap() {
        QueryResult::Rows { rows, .. } => (rows.iter())
            .map(|r| {
                r.values
                    .iter()
                    .map(spg_engine::eval::value_to_text)
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    let read = "SELECT id, hex(regexp_substr(v, bl)), hex(regexp_replace(v, bl, 'X')) \
                FROM t ORDER BY id";
    let want = [
        ["1", "E9", "58"],
        ["2", "809F813F", "58"],
        ["3", "80", "615862"],
    ];
    assert_eq!(rows(&mut e, read), want);
    let stored = rows(&mut e, "SELECT id, hex(s), hex(r) FROM c ORDER BY id");
    assert_eq!(stored, want);
}
