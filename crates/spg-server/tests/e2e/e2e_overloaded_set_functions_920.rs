//! 9.2.0 — a call in FROM of a set-returning function with several
//! overloads reaches the one its arguments' types choose: the values alone
//! do not tell a jsonb from a json, nor the type of a NULL, an enum or a
//! row. Expected values are PostgreSQL 18.6's.

use crate::common::ChildGuard;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn the_types_of_a_calls_arguments_choose_its_overload() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = ChildGuard(child);
    for sql in [
        "CREATE TYPE ct AS (a int, b text)",
        "CREATE TYPE en AS ENUM ('a', 'b')",
        "CREATE TABLE t (a int, j jsonb)",
        r#"INSERT INTO t VALUES (1, '{"k": 1}'), (NULL, NULL)"#,
    ] {
        ok(&mut s, sql);
    }
    for (name, types) in [
        ("js", &["jsonb", "text"][..]),
        ("co", &["ct", "int"]),
        ("e", &["en", "int"]),
        ("g", &["int", "bigint", "numeric"]),
    ] {
        for ty in types {
            ok(
                &mut s,
                &format!(
                    "CREATE FUNCTION {name}({ty}) RETURNS SETOF text LANGUAGE plpgsql \
                     AS 'BEGIN RETURN NEXT ''{ty}''; END'"
                ),
            );
        }
    }
    for (sql, want) in [
        ("SELECT * FROM js('{}'::jsonb)", "jsonb"),
        ("SELECT x.* FROM t, js(t.j) x", "jsonb,jsonb"),
        ("SELECT js('{}'::jsonb)", "jsonb"),
        ("SELECT js(j) FROM t", "jsonb,jsonb"),
        ("SELECT * FROM js('{}')", "text"),
        ("SELECT * FROM co(row(1, 'a')::ct)", "ct"),
        ("SELECT * FROM co(3)", "int"),
        ("SELECT * FROM e('a'::en)", "en"),
        ("SELECT * FROM e(1)", "int"),
        ("SELECT x.* FROM t, g(t.a) x", "int,int"),
        ("SELECT g(a) FROM t", "int,int"),
        ("SELECT g(a::numeric) FROM t", "numeric,numeric"),
        ("SELECT x.* FROM t, g(t.a::bigint) x", "bigint,bigint"),
        ("SELECT * FROM g(1.5)", "numeric"),
        ("SELECT * FROM g(5000000000)", "bigint"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    for sql in [
        "CREATE FUNCTION ov(int) RETURNS TABLE (a int) LANGUAGE sql AS 'SELECT $1'",
        "CREATE FUNCTION ov(text) RETURNS TABLE (b text, c int) LANGUAGE sql AS 'SELECT $1, 1'",
        "CREATE TABLE o (b text)",
        "INSERT INTO o VALUES ('one')",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT x.* FROM o, ov(o.b) x", "one|1"),
        ("SELECT x.* FROM o, ov(upper(o.b)) x", "ONE|1"),
        ("SELECT z.c FROM o, ov(o.b) z", "1"),
        ("SELECT x.* FROM o, ov(length(o.b)) x", "3"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
}
