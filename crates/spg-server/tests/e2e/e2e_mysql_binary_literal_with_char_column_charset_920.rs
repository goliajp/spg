//! 9.2.0 — a hexadecimal or bit literal beside a character column takes
//! the column's character set, as MySQL 9.7.4 coerces it: `concat(c,
//! x'41')`, `coalesce`, `ifnull`, `if`, `case`, `greatest` and a UNION of a
//! VARCHAR column and `x'41'` answer utf8mb4 text, and their column
//! definitions carry a text character set. Literals alone, or a binary
//! string that is not a literal, keep the answer binary (63). SPG answered
//! binary beside the column, so a driver read the column as bytes.

use crate::e2e_mysqlwire_column_meta_920::defs;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok, query_scalar, spawn};

const BINARY: u16 = 63;

#[test]
fn e2e_mysql_binary_literal_with_char_column_charset_920() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "bl");
    exec_ok(&mut s, "create table b1 (c varchar(10))");
    exec_ok(&mut s, "insert into b1 values ('abc')");
    for (expr, charset, value) in [
        ("concat(c, x'41')", "utf8mb4", "abcA"),
        ("concat(c, 0x41)", "utf8mb4", "abcA"),
        ("concat(c, b'1000001')", "utf8mb4", "abcA"),
        ("concat_ws('-', c, x'41')", "utf8mb4", "abc-A"),
        ("concat(c, concat(x'41', x'42'))", "utf8mb4", "abcAB"),
        ("coalesce(c, x'41')", "utf8mb4", "abc"),
        ("ifnull(c, x'41')", "utf8mb4", "abc"),
        ("if(1, c, x'41')", "utf8mb4", "abc"),
        ("case when 1 then c else x'41' end", "utf8mb4", "abc"),
        ("greatest(c, x'41')", "utf8mb4", "abc"),
        ("concat(x'41', x'42')", "binary", "AB"),
        ("concat('a', x'41')", "binary", "aA"),
        ("coalesce(x'41', x'42')", "binary", "A"),
        ("concat(c, cast('A' as binary))", "binary", "abcA"),
    ] {
        let sql = format!("select charset({expr}) from b1");
        assert_eq!(query_scalar(&mut s, &sql), charset, "{sql}");
        let sql = format!("select {expr} from b1");
        assert_eq!(query_scalar(&mut s, &sql), value, "{sql}");
        let wire = defs(&mut s, &sql)[0].1;
        assert_eq!(
            wire == BINARY,
            charset == "binary",
            "{sql}: charset id {wire}"
        );
    }
    for sql in [
        "select c from b1 union select x'41'",
        "select x'41' union select c from b1",
    ] {
        let wire = defs(&mut s, sql)[0].1;
        assert_ne!(wire, BINARY, "{sql}");
    }
    assert_eq!(
        query_scalar(
            &mut s,
            "select charset(c) from (select c from b1 union select x'41') u limit 1"
        ),
        "utf8mb4"
    );
}
