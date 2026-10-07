//! 9.2.0 — a value cast to an enum sorts in the enum's order, in ORDER BY
//! and in a window, and DISTINCT ON names its keys by position or output
//! name as ORDER BY does. SPG sorted `t::mood` as text, and refused
//! `DISTINCT ON (1) … ORDER BY 1` though the two name the same column.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_enum_cast_sorts_by_the_enum() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TYPE mood AS ENUM ('sad', 'ok', 'happy')");
    ok(&mut s, "CREATE DOMAIN md AS mood");
    ok(&mut s, "CREATE TABLE en (k int, t text)");
    ok(
        &mut s,
        "INSERT INTO en VALUES (1, 'sad'), (2, 'happy'), (3, 'ok')",
    );
    for (sql, want) in [
        (
            "SELECT string_agg(k::text, ',') FROM (SELECT k FROM en ORDER BY t::mood) x",
            "1,3,2",
        ),
        (
            "SELECT string_agg(k::text, ',') FROM (SELECT k FROM en ORDER BY t::md DESC) x",
            "2,3,1",
        ),
        (
            "SELECT string_agg(k || ':' || r, ',' ORDER BY k) FROM (SELECT k, rank() OVER (ORDER BY t::mood) r FROM en) x",
            "1:1,2:3,3:2",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "CREATE TABLE dn (k int, v text)");
    ok(&mut s, "INSERT INTO dn VALUES (1, 'a'), (1, 'b'), (2, 'c')");
    for (sql, want) in [
        (
            "SELECT string_agg(k || v, ',') FROM (SELECT DISTINCT ON (1) k, v FROM dn ORDER BY 1, 2) x",
            "1a,2c",
        ),
        (
            "SELECT string_agg(k || v, ',') FROM (SELECT DISTINCT ON (1) k, v FROM dn ORDER BY k, v DESC) x",
            "1b,2c",
        ),
        (
            "SELECT string_agg(kk || v, ',') FROM (SELECT DISTINCT ON (kk) k AS kk, v FROM dn ORDER BY 1, 2) x",
            "1a,2c",
        ),
        (
            "SELECT string_agg(k || v, ',') FROM (SELECT DISTINCT ON (2) k, v FROM dn ORDER BY v) x",
            "1a,1b,2c",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    let _ = child.kill();
    let _ = child.wait();
}
