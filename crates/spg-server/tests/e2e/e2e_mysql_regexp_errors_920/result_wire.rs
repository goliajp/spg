//! The column definitions MySQL 9.7.4 sends for regexp_substr and
//! regexp_replace: a character result as long as four bytes a character,
//! a binary one as long as its bytes, of the type its own bytes need, with
//! decimals 31; read directly, through a derived table, a WITH query or a
//! view, by name or by `*`. A shape not measured keeps the definition SPG
//! sent before.

use std::net::TcpStream;

use super::result_values::{Prepared, prepared};
use crate::e2e_mysqlwire_column_meta_920::defs;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok, spawn};

/// Character set, length, type, flags and decimals.
type Shape = (u16, u32, u8, u16, u8);

/// Read directly, by name and by `*` through a derived table, a WITH query and a view.
const EVERY_FORM: &[(&str, Shape)] = &[
    ("regexp_substr(v,'b')", (45, 36, 253, 0, 31)),
    ("regexp_substr(l,'b')", (45, 80, 253, 0, 31)),
    ("regexp_substr(lw,'b')", (45, 80000, 253, 0, 31)),
    ("regexp_substr(c5,'b')", (45, 20, 253, 0, 31)),
    ("regexp_substr(tt,'b')", (45, 1020, 253, 0, 31)),
    ("regexp_substr(tx,'b')", (45, 1048560, 250, 0, 31)),
    ("regexp_substr(tx,b4)", (63, 65535, 253, 128, 31)),
    ("regexp_substr(vb,X'62')", (63, 9, 253, 128, 31)),
    ("regexp_substr(b4,'b')", (63, 4, 253, 128, 31)),
    ("regexp_substr(bl,'b')", (63, 65535, 253, 128, 31)),
    ("regexp_substr(n,'b')", (45, 44, 253, 0, 31)),
    ("regexp_substr(bi,'b')", (45, 80, 253, 0, 31)),
    ("regexp_substr(nu,'b')", (45, 40, 253, 0, 31)),
    ("regexp_substr(n3,'b')", (45, 44, 253, 0, 31)),
    ("regexp_substr(n,X'62')", (63, 11, 253, 128, 31)),
    ("regexp_substr('abc','b')", (45, 12, 253, 0, 31)),
    ("regexp_substr('abc',b4)", (63, 12, 253, 128, 31)),
    ("regexp_substr(x'62',X'62')", (63, 1, 253, 128, 31)),
    ("regexp_substr(NULL,'b')", (45, 0, 253, 0, 31)),
    ("regexp_substr(NULL,NULL)", (63, 0, 253, 128, 31)),
    ("regexp_substr(CONCAT(v,'x'),'b')", (45, 40, 253, 0, 31)),
    ("regexp_substr(UNHEX('62'),X'62')", (63, 4, 253, 128, 31)),
    ("regexp_replace(v,'b','X')", (45, 67108864, 251, 0, 31)),
    ("regexp_replace(v,b4,'X')", (63, 16777216, 251, 128, 31)),
];

/// Of a function's result, read directly.
const MADE: &[(&str, Shape)] = &[
    ("regexp_substr(CONCAT(n,'x'),'b')", (45, 48, 253, 0, 31)),
    (
        "regexp_substr(CONCAT(vb,'x'),X'62')",
        (63, 13, 253, 128, 31),
    ),
    ("regexp_substr(LOWER(v),'b')", (45, 36, 253, 0, 31)),
    ("regexp_substr(UPPER(v),'b')", (45, 36, 253, 0, 31)),
    (
        "regexp_substr(UNHEX('616263'),X'62')",
        (63, 12, 253, 128, 31),
    ),
    ("regexp_substr(UNHEX(v),X'62')", (63, 18, 253, 128, 31)),
    (
        "regexp_substr(CAST(v AS BINARY),X'62')",
        (63, 36, 253, 128, 31),
    ),
    (
        "regexp_substr(regexp_substr(v,'b'),'b')",
        (45, 36, 253, 0, 31),
    ),
];

/// Over `tn`, whose columns but `b4` are NOT NULL: only a binary
/// regexp_replace of operands that cannot be NULL is NOT NULL.
const NOT_NULL: &[(&str, Shape)] = &[
    (
        "regexp_replace(nvb,X'62',X'58')",
        (63, 16777216, 251, 129, 31),
    ),
    ("regexp_replace(nb4,b4,'X')", (63, 16777216, 251, 128, 31)),
    ("regexp_replace(nb4,nb4,nb4)", (63, 16777216, 251, 129, 31)),
    ("regexp_replace(ni,nb4,nb4)", (63, 16777216, 251, 129, 31)),
    (
        "regexp_replace(x'616263',X'62',X'58')",
        (63, 16777216, 251, 129, 31),
    ),
    ("regexp_replace(nn,'b','X')", (45, 67108864, 251, 0, 31)),
];

/// Over `tg`, at the widths where the type changes.
const EDGES: &[(&str, Shape)] = &[
    ("regexp_substr(v512,'b')", (45, 2048, 253, 0, 31)),
    ("regexp_substr(v513,'b')", (45, 2052, 253, 0, 31)),
    ("regexp_substr(mt,'b')", (45, 268435440, 251, 0, 31)),
    ("regexp_substr(mt,b4)", (63, 16777215, 250, 128, 31)),
    ("regexp_substr(lt,'b')", (45, 4294967295, 251, 0, 31)),
    ("regexp_substr(lt,b4)", (63, 1073741823, 251, 128, 31)),
    ("regexp_substr(mb,'b')", (63, 16777215, 250, 128, 31)),
    ("regexp_substr(tb,'b')", (63, 255, 253, 128, 31)),
];

const COLUMNS: &str = "v varchar(9), l varchar(20) CHARACTER SET latin1, \
     lw varchar(20000) CHARACTER SET latin1, c5 char(5), tt tinytext, tx text, \
     vb varbinary(9), b4 binary(4), bl blob, n int, bi bigint, nu int unsigned, n3 int(3)";

/// What SPG sent for any string an expression computes.
const BEFORE: Shape = (45, 16_777_215, 253, 0, 0);

fn open(db: &str) -> (crate::common::ChildGuard, TcpStream) {
    let (guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, db);
    exec_ok(&mut s, &format!("CREATE TABLE t ({COLUMNS})"));
    exec_ok(&mut s, &format!("CREATE TABLE te ({COLUMNS})"));
    for sql in [
        "SET NAMES utf8mb4 COLLATE utf8mb4_0900_ai_ci",
        "INSERT INTO t VALUES ('abc', 'abc', 'abc', 'abc', 'abc', 'abc', 'abc', 'b', 'abc', \
         12, 12, 12, 12)",
        "CREATE TABLE tn (nn varchar(9) NOT NULL, nb4 binary(4) NOT NULL, \
         nvb varbinary(9) NOT NULL, ni int NOT NULL, b4 binary(4))",
        "INSERT INTO tn VALUES ('abc', 'b', 'abc', 12, 'b')",
        "CREATE TABLE tg (v512 varchar(512), v513 varchar(513), mt mediumtext, lt longtext, \
         tb tinyblob, mb mediumblob, b4 binary(4))",
        "INSERT INTO tg VALUES ('abc', 'abc', 'abc', 'abc', 'abc', 'abc', 'b')",
    ] {
        exec_ok(&mut s, sql);
    }
    (guard, s)
}

/// `sql`'s columns, over the text protocol and prepared, at prepare and at execute.
pub(super) fn sent(s: &mut TcpStream, sql: &str, want: &[(&str, Shape)]) {
    let want: Vec<_> = (want.iter())
        .map(|(n, (cs, len, ty, fl, dec))| ((*n).to_string(), *cs, *len, *ty, *fl, *dec))
        .collect();
    assert_eq!(defs(s, sql), want, "{sql}");
    match prepared(s, sql) {
        Prepared::Rows(at_prepare, at_execute, _) => {
            assert_eq!(at_prepare, want, "{sql} prepared");
            assert_eq!(at_execute, want, "{sql} executed");
        }
        other => panic!("{sql}: {other:?}"),
    }
}

#[test]
fn mysql_regexp_columns_are_defined_as_mysql_defines_them() {
    let (_guard, mut s) = open("regexp_wire");
    for (i, (e, shape)) in EVERY_FORM.iter().enumerate() {
        exec_ok(&mut s, &format!("CREATE VIEW v{i} AS SELECT {e} a FROM t"));
        let body = format!("SELECT {e} a FROM t");
        for sql in [
            body.clone(),
            format!("SELECT {e} a FROM te"),
            format!("SELECT a FROM ({body}) d"),
            format!("SELECT * FROM ({body}) d"),
            format!("WITH w AS ({body}) SELECT a FROM w"),
            format!("WITH w AS ({body}) SELECT * FROM w"),
            format!("SELECT a FROM v{i}"),
            format!("SELECT * FROM v{i}"),
        ] {
            sent(&mut s, &sql, &[("a", *shape)]);
        }
    }
    for (table, shapes) in [("t", MADE), ("tn", NOT_NULL), ("tg", EDGES)] {
        for (e, shape) in shapes {
            sent(
                &mut s,
                &format!("SELECT {e} a FROM {table}"),
                &[("a", *shape)],
            );
        }
    }
}

/// A `*` gives each column it covers its own definition, a column read
/// from a table the one it had.
#[test]
fn mysql_regexp_columns_keep_their_definitions_under_a_star() {
    let (_guard, mut s) = open("regexp_wire_star");
    let body = "SELECT regexp_substr(b4, 'b') a, regexp_substr(v, 'b') b, v FROM t";
    let three = [
        ("a", (63, 4, 253, 128, 31)),
        ("b", (45, 36, 253, 0, 31)),
        ("v", (45, 36, 253, 0, 0)),
    ];
    sent(&mut s, &format!("SELECT * FROM ({body}) d"), &three);
    sent(
        &mut s,
        &format!("WITH w AS ({body}) SELECT * FROM w"),
        &three,
    );
    let mut four = three.to_vec();
    four.push(("l", (45, 80, 253, 0, 0)));
    sent(
        &mut s,
        &format!("SELECT d.*, t.l FROM ({body}) d, t"),
        &four,
    );
}

/// A function form not measured, and a connection not of utf8mb4, keep
/// the definition SPG sent before.
#[test]
fn mysql_regexp_columns_not_measured_are_sent_as_before() {
    let (_guard, mut s) = open("regexp_wire_before");
    for e in [
        "regexp_substr(CONCAT(v, NULL),'b')",
        "regexp_substr(CONCAT(l,'x'),'b')",
        "regexp_substr(LOWER(l),'b')",
    ] {
        sent(&mut s, &format!("SELECT {e} a FROM t"), &[("a", BEFORE)]);
    }
    exec_ok(&mut s, "SET NAMES latin1");
    sent(
        &mut s,
        "SELECT regexp_substr(v, 'b') a FROM t",
        &[("a", BEFORE)],
    );
}
