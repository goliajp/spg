//! 9.2.0 — a table made by `CREATE TABLE … AS` and a view keep the types
//! their columns came with.
//!
//! A domain column came out as its base type and a composite as `jsonb`,
//! so a CTAS table took values its domain refuses; a view's columns lost
//! every user type and every length and precision (`numeric(10,2)` as
//! `numeric`), while `varchar(5) || 'y'` claimed to be `varchar`. And a
//! NUMERIC declared without a precision was published as `numeric(0,0)`,
//! a type PostgreSQL refuses, so a dump of it did not restore. Expected
//! values are PostgreSQL 18.6's for the same statements.

use std::io::Write;
use std::net::TcpStream;

use crate::e2e_drop_column_920::{err, start};
use crate::e2e_table_locks_920::{msg, ok, q, unique_dir};

/// Each column's type modifier as a Describe of `sql` announces it.
pub(crate) fn described_typmods(s: &mut TcpStream, sql: &str) -> Vec<i32> {
    let mut parse = vec![0];
    parse.extend_from_slice(sql.as_bytes());
    parse.extend_from_slice(&[0, 0, 0]);
    let mut out = vec![b'P'];
    out.extend_from_slice(&((parse.len() + 4) as u32).to_be_bytes());
    out.extend_from_slice(&parse);
    out.extend_from_slice(&[b'D', 0, 0, 0, 6, b'S', 0, b'S', 0, 0, 0, 4]);
    s.write_all(&out).unwrap();
    let mut mods = Vec::new();
    loop {
        let (ty, body) = msg(s);
        if ty == b'T' {
            let n = u16::from_be_bytes([body[0], body[1]]) as usize;
            let mut at = 2;
            for _ in 0..n {
                at += body[at..].iter().position(|&c| c == 0).unwrap() + 1;
                let m = &body[at + 12..at + 16];
                mods.push(i32::from_be_bytes([m[0], m[1], m[2], m[3]]));
                at += 18;
            }
        }
        if ty == b'Z' {
            return mods;
        }
    }
}

#[test]
fn derived_columns_keep_their_types() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE en AS ENUM ('a','b')",
        "CREATE DOMAIN dm AS int CHECK (VALUE > 0)",
        "CREATE TYPE co AS (x int, y text)",
        "CREATE TABLE src (e en, d dm, c co, n numeric(10,2), v varchar(5), u numeric)",
        "INSERT INTO src VALUES ('a', 1, ROW(1,'q'), 1.5, 'x', 2)",
        "CREATE TABLE ct AS SELECT * FROM src",
        "CREATE TABLE ce AS SELECT 'a'::en AS e, 1::dm AS d, ROW(2,'r')::co AS c, \
         n + 1 AS n1, v || 'y' AS v2 FROM src",
        "CREATE TABLE cj AS SELECT s.d, s.c FROM src s JOIN src t ON true",
        "CREATE VIEW vv AS SELECT * FROM src",
        "CREATE VIEW ve AS SELECT 'a'::en AS e, 1::dm AS d, n + 1 AS n1, v || 'y' AS v2 FROM src",
    ] {
        ok(&mut s, sql);
    }
    let types = q(
        &mut s,
        "SELECT c.relname || '.' || a.attname || '=' || format_type(a.atttypid, a.atttypmod) \
         FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid \
         WHERE c.relname IN ('src','ct','ce','cj','vv','ve') AND a.attnum > 0 \
         ORDER BY c.relname, a.attnum",
    )
    .unwrap()
    .join(" ");
    assert_eq!(
        types,
        "ce.e=en ce.d=dm ce.c=co ce.n1=numeric ce.v2=text cj.d=dm cj.c=co \
         ct.e=en ct.d=dm ct.c=co ct.n=numeric(10,2) ct.v=character varying(5) ct.u=numeric \
         src.e=en src.d=dm src.c=co src.n=numeric(10,2) src.v=character varying(5) src.u=numeric \
         ve.e=en ve.d=dm ve.n1=numeric ve.v2=text \
         vv.e=en vv.d=dm vv.c=co vv.n=numeric(10,2) vv.v=character varying(5) vv.u=numeric"
    );
    for (sql, rows) in [
        ("SELECT * FROM ct", "a|1|(1,q)|1.50|x|2"),
        ("SELECT * FROM ce", "a|1|(2,r)|2.50|xy"),
        ("SELECT * FROM vv", "a|1|(1,q)|1.50|x|2"),
    ] {
        assert_eq!(q(&mut s, sql).unwrap().join("\n"), rows, "{sql}");
    }
    // a Describe announces a column's length and precision, and none for
    // an expression's result
    assert_eq!(
        described_typmods(&mut s, "SELECT n, v, n + 1, v || 'y' FROM src"),
        vec![655_366, 9, -1, -1]
    );
    // a CTAS that copied no row still stores a domain as its base type
    ok(&mut s, "CREATE TABLE e AS SELECT 1::dm AS d WHERE false");
    ok(&mut s, "INSERT INTO e VALUES (10), (9)");
    assert_eq!(
        q(&mut s, "SELECT d FROM e ORDER BY d").unwrap().join(" "),
        "9 10"
    );
    // the CTAS table's domain column holds to the domain
    let e = err(&mut s, "INSERT INTO ct (d) VALUES (-1)");
    assert!(
        e.contains("value for domain dm violates check constraint \"dm_check\""),
        "{e}"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn bit_cast_description_preserves_explicit_width() {
    let (_child, mut s) = bit_typmod_server();
    let sql = "SELECT 10::bit(4), 42::bit(8) AS chosen, '101'::bit varying(5), NULL::bit(9)";
    assert_eq!(q(&mut s, sql).unwrap(), ["1010|00101010|101|NULL"]);
    assert_eq!(described_typmods(&mut s, sql), [4, 8, 5, 9]);
}

fn bit_typmod_server() -> (crate::common::ChildGuard, TcpStream) {
    let (child, stream) = start(&unique_dir());
    (crate::common::ChildGuard(child), stream)
}

#[test]
fn bit_typmods_survive_derived_tables() {
    let (_child, mut s) = bit_typmod_server();
    let derived = "SELECT * FROM (SELECT 10::bit(4)) AS d";
    assert_eq!(q(&mut s, derived).unwrap(), ["1010"]);
    assert_eq!(described_typmods(&mut s, derived), [4]);
}

#[test]
fn bit_typmods_survive_views() {
    let (_child, mut s) = bit_typmod_server();
    ok(&mut s, "CREATE VIEW r99_bits AS SELECT 10::bit(4)");
    let view = "SELECT * FROM r99_bits";
    assert_eq!(q(&mut s, view).unwrap(), ["1010"]);
    assert_eq!(described_typmods(&mut s, view), [4]);
    assert_eq!(
        q(
            &mut s,
            "SELECT attname, atttypid, atttypmod FROM pg_attribute \
             WHERE attrelid = 'r99_bits'::regclass AND attnum > 0 ORDER BY attnum"
        )
        .unwrap(),
        ["bit|1560|4"]
    );
}

#[test]
fn unconstrained_bit_results_have_no_typmod() {
    let (_child, mut s) = bit_typmod_server();
    let sql = "SELECT B'011', '101'::varbit, 1::bit(3) || 2::bit(3)";
    assert_eq!(q(&mut s, sql).unwrap(), ["011|101|001010"]);
    assert_eq!(described_typmods(&mut s, sql), [-1, -1, -1]);
}
