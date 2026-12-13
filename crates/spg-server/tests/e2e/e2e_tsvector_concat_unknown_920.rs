//! 9.2.0 — an untyped literal beside a tsvector, a bytea or a bit string
//! is read as that type, so `||` is the type's own concatenation and not
//! text concatenation, as in PostgreSQL 18.6.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_untyped_literal_takes_the_typed_side() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in [
        (
            "SELECT ('a:1A'::tsvector || 'a:1B b:2C')::text",
            "'a':1A,2B 'b':3C",
        ),
        (
            "SELECT pg_typeof('a:1A'::tsvector || 'a:1B b:2C')::text",
            "tsvector",
        ),
        ("SELECT ('b:2' || 'a:1'::tsvector)::text", "'a':3 'b':2"),
        ("SELECT ('\\x01'::bytea || '\\x02')::text", "\\x0102"),
        ("SELECT ('\\x01' || '\\x02'::bytea)::text", "\\x0102"),
        ("SELECT pg_typeof(B'10' || '01')::text", "bit varying"),
        ("SELECT (B'10' || '01')::text", "1001"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "CREATE TABLE tc (v tsvector, b bytea)");
    ok(&mut s, "INSERT INTO tc VALUES ('a:1A', '\\x01')");
    ok(&mut s, "UPDATE tc SET v = v || 'zz:1', b = b || '\\x0a'");
    assert_eq!(one(&mut s, "SELECT v::text FROM tc"), "'a':1A 'zz':2");
    assert_eq!(one(&mut s, "SELECT b::text FROM tc"), "\\x010a");
    ok(&mut s, "UPDATE tc SET v = 'q:3' || v");
    assert_eq!(one(&mut s, "SELECT v::text FROM tc"), "'a':4A 'q':3 'zz':5");
    let msgs = query(&mut s, "select 'a:1'::tsvector || 'bad:x'");
    let e = msgs.iter().find(|m| m.ty == b'E').expect("refused");
    assert_eq!(
        field(&e.body, b'M').as_deref(),
        Some("syntax error in tsvector: \"bad:x\"")
    );
    assert_eq!(field(&e.body, b'P').as_deref(), Some("27"));
    let _ = child.kill();
}

#[test]
fn tsvector_typed_literal_has_the_cast_type_and_value() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in [
        ("SELECT tsvector 'a b'", "'a' 'b'"),
        ("SELECT TSVECTOR 'b:2 a:1 b:4'", "'a':1 'b':2,4"),
        ("SELECT pg_typeof(tsvector '')::text", "tsvector"),
        ("SELECT tsvector FROM (VALUES (42)) v(tsvector)", "42"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    let msgs = query(&mut s, "SELECT tsvector 'bad:'");
    let error = msgs.iter().find(|m| m.ty == b'E').unwrap();
    assert_eq!(
        field(&error.body, b'M').as_deref(),
        Some("syntax error in tsvector: \"bad:\"")
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
