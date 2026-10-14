//! 9.2.0 — enum columns of a joined row compare by the enum's order, as
//! on PostgreSQL 18.6, in a join condition as in a WHERE. A joined row
//! names its columns `table.column`, and the lookup that tells an enum
//! column from a text one matched the bare name only, so `ON … AND
//! t.a < t.b`, `min(t.a)` over a join and `greatest(t.a, u.c)` compared
//! the labels as text and returned other rows.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_joined_enum_compares_by_its_order() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE mood AS ENUM ('ok', 'bad')",
        "CREATE TABLE t (a mood, b mood, n int)",
        "INSERT INTO t VALUES ('ok', 'bad', 1), ('bad', 'ok', 2), ('bad', 'bad', 3)",
        "CREATE TABLE u (n int, c mood)",
        "INSERT INTO u VALUES (1, 'bad'), (2, 'ok'), (3, 'ok')",
        "CREATE TABLE w (n int, a text)",
        "INSERT INTO w VALUES (1, 'x'), (2, 'y'), (3, 'z')",
    ] {
        ok(&mut s, sql);
    }
    for on in ["t.a < t.b", "a < b", "t.a < 'bad'", "u.c > t.a", "c > a"] {
        let sql = format!("SELECT t.n FROM t JOIN u ON t.n = u.n AND {on} ORDER BY 1");
        assert_eq!(ok(&mut s, &sql), ["1"], "{sql}");
    }
    assert_eq!(
        ok(
            &mut s,
            "SELECT t.n FROM t LEFT JOIN u ON t.n = u.n AND u.c < t.b ORDER BY 1"
        ),
        ["1", "2", "3"]
    );
    assert_eq!(
        ok(
            &mut s,
            "SELECT t.n, t.a FROM t JOIN u ON t.n = u.n ORDER BY t.a, t.n"
        ),
        ["1|ok", "2|bad", "3|bad"]
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT min(t.a), max(u.c) FROM t JOIN u ON t.n = u.n"
        ),
        "ok|bad"
    );
    assert_eq!(
        ok(
            &mut s,
            "SELECT greatest(t.a, u.c) FROM t JOIN u ON t.n = u.n ORDER BY t.n"
        ),
        ["bad", "bad", "bad"]
    );
    // the table a column is named by decides its type when another
    // joined table has a column of that name
    assert_eq!(
        ok(
            &mut s,
            "SELECT t.n FROM t JOIN w ON t.n = w.n AND t.a < t.b ORDER BY 1"
        ),
        ["1"]
    );
    assert_eq!(
        one(&mut s, "SELECT min(t.a) FROM t JOIN w ON t.n = w.n"),
        "ok"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
