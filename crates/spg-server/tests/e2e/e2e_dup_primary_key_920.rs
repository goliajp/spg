//! 9.2.0 — a CREATE TABLE with two PRIMARY KEY clauses, column or table
//! constraints alike, is refused as PostgreSQL 18.6 refuses it: SQLSTATE
//! 42P16, the caret under the second one. It was taken as one key over
//! both columns, so neither column was unique on its own.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_second_primary_key_is_refused_at_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, table, at) in [
        (
            "create table t (a int primary key, b int primary key)",
            "t",
            "42",
        ),
        (
            "create table t2 (a int primary key, b int, primary key (b))",
            "t2",
            "44",
        ),
        (
            "create table t5 (a int constraint p1 primary key, b int constraint p2 primary key)",
            "t5",
            "57",
        ),
        (
            "create table t4 (a int not null, b int, primary key (a, b), c int primary key)",
            "t4",
            "67",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect("refused");
        let message = format!("multiple primary keys for table \"{table}\" are not allowed");
        assert_eq!(field(&e.body, b'C').as_deref(), Some("42P16"), "{sql}");
        assert_eq!(field(&e.body, b'M').as_deref(), Some(message.as_str()));
        assert_eq!(field(&e.body, b'P').as_deref(), Some(at), "{sql}");
    }
    let count = "SELECT count(*) FROM pg_class WHERE relname IN ('t', 't2', 't4', 't5')";
    assert_eq!(one(&mut s, count), "0");
    ok(&mut s, "create table t6 (a int primary key, b int)");
    let msgs = query(&mut s, "alter table t6 add column c int primary key");
    let e = msgs.iter().find(|m| m.ty == b'E').expect("refused");
    assert_eq!(field(&e.body, b'C').as_deref(), Some("42P16"));
    let _ = child.kill();
}

/// The log the published 9.1.0 server left when killed after these
/// statements, before any checkpoint, replays to what it committed:
///
/// ```text
///   create table t (a int primary key, b int primary key)
///   insert into t values (1, 1), (1, 2)
///   create table t3 (a int, b int, constraint p1 primary key (a), primary key (b))
///   insert into t3 values (5, 6)
/// ```
#[test]
fn an_older_release_log_with_two_keys_replays() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution/910-wal-dup-primary-key");
    let dir = unique_dir();
    crate::e2e_comments_920::copy_dir(&fixture, &dir);
    let (mut child, mut s) = start(&dir);
    let t = "SELECT string_agg(a || ':' || b, ',' ORDER BY b) FROM t";
    assert_eq!(one(&mut s, t), "1:1,1:2");
    assert_eq!(one(&mut s, "SELECT a || ':' || b FROM t3"), "5:6");
    // what this release writes runs by its own rule
    let msgs = query(
        &mut s,
        "create table t9 (a int primary key, b int primary key)",
    );
    let e = msgs.iter().find(|m| m.ty == b'E').expect("refused");
    assert_eq!(field(&e.body, b'C').as_deref(), Some("42P16"));
    let _ = child.kill();
}
