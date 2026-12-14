//! regexp_substr and regexp_replace give a binary string or raise 3995 as
//! MySQL 9.7.4 does, from the kind of each string operand: a BINARY or BLOB
//! column beside a character string makes a binary string, an integer
//! column beside a binary string is read as its digits' bytes, and a
//! replacement can raise 3995 of its own. The error comes before any row
//! is read, in a derived table, a WITH query and a UNION too, and a view
//! or derived table that reads a binary result holds its bytes.

use std::net::TcpStream;

use crate::e2e_mysqlwire_column_meta_920::parse_def;
use crate::e2e_mysqlwire_query::{
    auth_open_mode_with_db, err_of, err_parts, exec_ok, is_result_eof, query_rows,
    read_columns_eof, read_lenenc, read_lenenc_string, read_packet, spawn, write_packet,
};

pub(super) type Rows = Vec<Vec<Option<String>>>;
pub(super) type Def = (String, u16, u32, u8, u16, u8);
pub(super) type Error = (u16, String, String);

/// A prepared statement's outcome: refused by COM_STMT_PREPARE, by
/// COM_STMT_EXECUTE, or its columns (as prepared and as executed) and rows.
#[derive(Debug, PartialEq)]
pub(super) enum Prepared {
    Prepare(Error),
    Execute(Error),
    Rows(Vec<Def>, Vec<Def>, Rows),
}

/// `sql` prepared and executed, every column a string.
pub(super) fn prepared(s: &mut TcpStream, sql: &str) -> Prepared {
    let mut prepare = vec![0x16];
    prepare.extend_from_slice(sql.as_bytes());
    write_packet(s, 0, &prepare);
    let (_, ok) = read_packet(s);
    if ok[0] == 0xff {
        return Prepared::Prepare(err_parts(&ok));
    }
    let id = ok[1..5].to_vec();
    let columns = usize::from(u16::from_le_bytes([ok[5], ok[6]]));
    let defs = |s: &mut TcpStream, n: usize| {
        let defs: Vec<Def> = (0..n).map(|_| parse_def(&read_packet(s).1)).collect();
        if n > 0 {
            read_columns_eof(s);
        }
        defs
    };
    let at_prepare = defs(s, columns);
    let mut execute = vec![0x17];
    execute.extend_from_slice(&id);
    execute.extend_from_slice(&[0, 1, 0, 0, 0]);
    write_packet(s, 0, &execute);
    let (_, head) = read_packet(s);
    let out = if head[0] == 0xff {
        Prepared::Execute(err_parts(&head))
    } else {
        let n = usize::try_from(read_lenenc(&head, 0).0).unwrap();
        let at_execute = defs(s, n);
        let mut rows = Vec::new();
        loop {
            let (_, row) = read_packet(s);
            if is_result_eof(&row) {
                break;
            }
            rows.push(binary_row(&row, n));
        }
        Prepared::Rows(at_prepare, at_execute, rows)
    };
    let mut close = vec![0x19];
    close.extend_from_slice(&id);
    write_packet(s, 0, &close);
    out
}

fn binary_row(row: &[u8], n: usize) -> Vec<Option<String>> {
    let bitmap = &row[1..1 + (n + 7 + 2) / 8];
    let mut pos = 1 + bitmap.len();
    (0..n)
        .map(|i| {
            let bit = i + 2;
            if bitmap[bit / 8] & (1 << (bit % 8)) != 0 {
                return None;
            }
            let (v, used) = read_lenenc_string(row, pos);
            pos += used;
            Some(String::from_utf8(v).unwrap())
        })
        .collect()
}

pub(super) fn rows_of(p: Prepared) -> Rows {
    match p {
        Prepared::Rows(_, _, rows) => rows,
        other => panic!("{other:?}"),
    }
}

pub(super) const COLUMNS: &str = "v varchar(9), l varchar(20) CHARACTER SET latin1, \
     vb varbinary(9), b4 binary(4), bl blob, lb longblob, n int, w varchar(9), f binary(4)";

/// A session over tables `t` (one row) and `te` (none) of [`COLUMNS`].
pub(super) fn open(db: &str) -> (crate::common::ChildGuard, TcpStream) {
    let (guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, db);
    exec_ok(&mut s, "SET NAMES utf8mb4 COLLATE utf8mb4_0900_ai_ci");
    exec_ok(&mut s, &format!("CREATE TABLE t ({COLUMNS})"));
    exec_ok(&mut s, &format!("CREATE TABLE te ({COLUMNS})"));
    exec_ok(
        &mut s,
        "INSERT INTO t VALUES ('abc', 'abc', 'abc', 'b', 'abc', 'abc', 12, 'a中b', 'ab')",
    );
    (guard, s)
}

fn mismatch(first: &str, other: &str, name: &str) -> Error {
    (
        3995,
        "HY000".into(),
        format!(
            "Character set '{first}' cannot be used in conjunction with '{other}' in call to {name}."
        ),
    )
}

/// The same row by both protocols.
fn one(s: &mut TcpStream, sql: &str) -> Vec<Option<String>> {
    let text = query_rows(s, sql);
    assert_eq!(text.len(), 1, "{sql}: {text:?}");
    assert_eq!(rows_of(prepared(s, sql)), text, "prepared {sql}");
    text.into_iter().next().unwrap()
}

#[test]
fn mysql_regexp_results_take_the_operands_kinds() {
    let (_guard, mut s) = open("regexp_result_values");
    let some = |v: &str| Some(v.to_string());
    for (expr, want) in [
        ("hex(regexp_substr(b4, 'b'))", some("62")),
        ("hex(regexp_substr(bl, 'b'))", some("62")),
        ("regexp_substr(v, b4)", None),
        ("regexp_substr('abc', b4)", None),
        ("hex(regexp_replace(b4, b4, 'X'))", some("58")),
        ("hex(regexp_replace(v, 'b', b4))", some("616200000063")),
        ("hex(regexp_replace(n, b4, 'X'))", some("3132")),
        ("regexp_substr(n, X'62')", None),
        ("hex(regexp_substr(n, X'31'))", some("31")),
        ("regexp_substr(n, '1')", some("1")),
        ("hex(regexp_replace(n, X'62', X'58'))", some("3132")),
        ("hex(regexp_replace(w, f, 'X'))", some("613F62")),
        ("hex(regexp_replace(w, 'b', f))", some("61E4B8AD61620000")),
        ("hex(regexp_substr(vb, X'42', 1, 1, 'i'))", some("62")),
        ("regexp_substr(vb, X'42', 1, 1, 'c')", None),
        ("hex(regexp_substr(b4, 'b', 1, 1, 'c'))", some("62")),
        // an outer query's integer column is read as its digits as before
        ("(SELECT regexp_substr(t.n, '1'))", some("1")),
        ("(SELECT regexp_replace(t.n, '1', 'x'))", some("x2")),
        // no shape: the value SPG gave before
        ("regexp_substr(n, 'b' COLLATE utf8mb4_bin)", None),
    ] {
        assert_eq!(
            one(&mut s, &format!("SELECT {expr} FROM t")),
            [want],
            "{expr}"
        );
    }
    assert_eq!(
        rows_of(prepared(&mut s, "SELECT regexp_substr(n, X'62') FROM te")),
        Rows::new()
    );
}

#[test]
fn mysql_regexp_mismatches_fail_before_any_row() {
    let (_guard, mut s) = open("regexp_result_errors");
    let at = "utf8mb4_0900_ai_ci";
    let replace = mismatch("binary", at, "regexp_replace");
    let cast = mismatch(at, "binary", "regexp_substr");
    for (expr, want) in [
        ("regexp_replace(b4, 'b', 'X')", replace.clone()),
        ("regexp_replace(NULL, X'62', 'X')", replace.clone()),
        ("regexp_replace(UNHEX('62'), NULL, 'X')", replace.clone()),
        ("regexp_replace('abc', b4, 'X')", replace.clone()),
        (
            "regexp_replace(v, b4, X'58')",
            mismatch("binary", "binary", "regexp_replace"),
        ),
        ("regexp_substr(CAST(n AS CHAR), X'62')", cast.clone()),
        (
            "regexp_substr(l, X'62')",
            mismatch("latin1_swedish_ci", "binary", "regexp_substr"),
        ),
        // SPG's answers: MySQL reads these two as binary strings
        ("regexp_substr(n+0, X'62')", cast.clone()),
        ("regexp_substr(12, X'62')", cast.clone()),
        (
            "regexp_replace(12, 'b', X'58')",
            mismatch(at, "binary", "regexp_replace"),
        ),
        // no shape, and an integer column is read as text
        ("regexp_substr(n, CAST('b' AS BINARY(2)))", cast.clone()),
    ] {
        for table in ["t", "te"] {
            let sql = format!("SELECT {expr} a FROM {table}");
            assert_eq!(err_of(&mut s, &sql), want, "{sql}");
            assert_eq!(
                prepared(&mut s, &sql),
                Prepared::Prepare(want.clone()),
                "{sql}"
            );
        }
    }
    // SPG takes these, which MySQL refuses as syntax, and refuses on a row
    for expr in [
        "regexp_substr(CAST(n AS VARCHAR), X'62')",
        "regexp_substr(CAST(n AS `Varchar`), X'62')",
        "(SELECT hex(regexp_substr(t.n, X'31')))",
    ] {
        let sql = format!("SELECT {expr} a FROM t");
        assert_eq!(err_of(&mut s, &sql), cast, "{sql}");
        assert_eq!(
            prepared(&mut s, &sql),
            Prepared::Execute(cast.clone()),
            "{sql}"
        );
    }
    let inner = "SELECT regexp_replace(b4,'b','X') a FROM";
    for table in ["t", "te"] {
        for sql in [
            format!("SELECT a FROM ({inner} {table}) d"),
            format!("SELECT * FROM ({inner} {table}) d"),
            format!("WITH w AS ({inner} {table}) SELECT a FROM w"),
            format!("{inner} {table} UNION ALL {inner} {table}"),
        ] {
            assert_eq!(
                prepared(&mut s, &sql),
                Prepared::Prepare(replace.clone()),
                "{sql}"
            );
        }
    }
    assert_eq!(
        err_of(&mut s, &format!("CREATE VIEW vx AS {inner} t")),
        replace
    );
    assert_eq!(
        err_of(
            &mut s,
            "CREATE VIEW vv AS SELECT regexp_substr(v, X'62') a FROM t"
        ),
        cast
    );
}

/// The connection's collation names an integer column in the error.
#[test]
fn mysql_regexp_names_an_integer_column_by_the_connection() {
    let (_guard, mut s) = open("regexp_result_connection");
    exec_ok(&mut s, "SET NAMES utf8mb4 COLLATE utf8mb4_general_ci");
    let want = mismatch("utf8mb4_general_ci", "binary", "regexp_substr");
    let sql = "SELECT regexp_substr(n, lb) FROM t";
    assert_eq!(err_of(&mut s, sql), want);
    assert_eq!(prepared(&mut s, sql), Prepared::Execute(want));
}

/// A ZEROFILL column is read as SPG read it before.
#[test]
fn mysql_regexp_reads_a_zerofill_column_as_before() {
    let (_guard, mut s) = open("regexp_result_zerofill");
    exec_ok(&mut s, "CREATE TABLE tz (z int(5) zerofill)");
    exec_ok(&mut s, "INSERT INTO tz VALUES (7)");
    assert_eq!(
        one(
            &mut s,
            "SELECT regexp_substr(z, '7'), regexp_replace(z, '7', 'x'), regexp_substr(z, '0') FROM tz"
        ),
        [Some("7".into()), Some("x".into()), None]
    );
    // MySQL reads the padded digits beside a binary string, `37`
    let sql = "SELECT hex(regexp_substr(z, X'37')) FROM tz";
    let want = mismatch("utf8mb4_0900_ai_ci", "binary", "regexp_substr");
    assert_eq!(err_of(&mut s, sql), want);
    assert_eq!(prepared(&mut s, sql), Prepared::Prepare(want));
}

#[test]
fn mysql_regexp_binary_results_read_back_through_views_and_derived_tables() {
    let (_guard, mut s) = open("regexp_result_views");
    exec_ok(
        &mut s,
        "CREATE VIEW vn AS SELECT regexp_substr(n, X'62') a, regexp_substr(x'62', X'62') b, \
         regexp_substr(UNHEX('62'), X'62') c, regexp_replace(vb, X'62', X'58') d FROM t",
    );
    let hex = |v: &[&str]| -> Vec<Option<String>> {
        v.iter()
            .map(|x| (*x != "NULL").then(|| (*x).to_string()))
            .collect()
    };
    assert_eq!(
        one(&mut s, "SELECT hex(a), hex(b), hex(c), hex(d) FROM vn"),
        hex(&["NULL", "62", "62", "615863"])
    );
    assert_eq!(
        query_rows(
            &mut s,
            "SELECT column_name, data_type FROM information_schema.columns \
             WHERE table_name = 'vn' ORDER BY ordinal_position",
        ),
        // MySQL says varbinary for a, b and c and longblob for d; SPG names
        // every binary column of a view blob
        [["a", "blob"], ["b", "blob"], ["c", "blob"], ["d", "blob"]]
            .map(|r| r.map(|c| Some(c.to_string())).to_vec())
    );
    exec_ok(
        &mut s,
        "CREATE VIEW vw AS SELECT regexp_substr(vb, X'62') a, regexp_substr(b4, 'b') b, \
         regexp_replace(v, b4, 'X') c FROM t",
    );
    let read = "SELECT hex(a), hex(b), hex(c) FROM vw";
    assert_eq!(one(&mut s, read), hex(&["62", "62", "616263"]));
    for sql in [
        "SELECT hex(a) FROM (SELECT regexp_substr(b4,'b') a FROM t) d",
        "WITH w AS (SELECT regexp_substr(b4,'b') a FROM t) SELECT hex(a) FROM w",
    ] {
        assert_eq!(one(&mut s, sql), hex(&["62"]), "{sql}");
    }
    let union = "SELECT a FROM (SELECT regexp_substr(vb, X'62') a FROM t) d \
                 UNION ALL SELECT a FROM (SELECT regexp_substr(vb, X'62') a FROM t) d";
    assert_eq!(query_rows(&mut s, union), [hex(&["b"]), hex(&["b"])]);
    let Prepared::Rows(at_prepare, at_execute, rows) = prepared(&mut s, union) else {
        panic!("{union}");
    };
    assert_eq!(rows, [hex(&["b"]), hex(&["b"])]);
    assert_eq!((at_prepare[0].1, at_execute[0].1), (63, 63));
}

/// A PostgreSQL session's regexp_substr is text, as it was.
#[test]
fn pg_regexp_substr_stays_text() {
    let dir = crate::e2e_table_locks_920::unique_dir();
    let (raw, addrs) = crate::common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_pgwire()
        .spawn();
    let _guard = crate::common::ChildGuard(raw);
    let mut p = crate::e2e_database_names_920::login(&addrs.pgwire.expect("pg"), None).unwrap();
    let typed =
        crate::e2e_table_locks_920::ok(&mut p, "SELECT pg_typeof(regexp_substr('abc', 'b'))");
    assert_eq!(typed, ["text"]);
}
