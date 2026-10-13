//! 9.2.0 — `bit` and `bit varying` told apart. One value carries both, so
//! SPG called every bit string `bit varying`: a `bit(3)` column, an element
//! of a `bit(3)[]`, and what `&`, `|`, `#`, `~`, `<<`, `>>`, substring,
//! overlay and set_bit answer, which PostgreSQL 18.6 types `bit` (`||` is
//! `bit varying`). `coalesce(b, B'000')` was refused as two types that do
//! not match, `substr` of a bit string answered where PG has no such
//! function, an untyped literal placed into a bytea was read as text, and
//! `max(bit)` answered over no rows where PG refuses it outright.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::{err, start};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn bit_and_bit_varying_are_two_types() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(
        &mut s,
        "CREATE TABLE tb (b bit(3), v varbit, ab bit(3)[], y bytea, f bool)",
    );
    for (sql, want) in [
        (
            "SELECT max(b) FROM tb WHERE false",
            "function max(bit) does not exist",
        ),
        (
            "SELECT min(v) FROM tb",
            "function min(bit varying) does not exist",
        ),
        (
            "SELECT max(f) FROM tb",
            "function max(boolean) does not exist",
        ),
        (
            "SELECT max(b) OVER () FROM tb",
            "function max(bit) does not exist",
        ),
        (
            "SELECT max(b::varbit) FROM tb",
            "function max(bit varying) does not exist",
        ),
    ] {
        let e = err(&mut s, sql);
        assert!(e.contains(want), "{sql}: {e}");
    }
    ok(
        &mut s,
        "INSERT INTO tb VALUES (B'101', B'11', '{101,010}', '\\x0102', true)",
    );
    for (sql, want) in [
        (
            "SELECT pg_typeof(b), pg_typeof(v), pg_typeof(ab), pg_typeof(ab[1]) FROM tb",
            "bit|bit varying|bit[]|bit\n",
        ),
        (
            "SELECT pg_typeof(b & B'111'), pg_typeof(v & v), pg_typeof(~v), pg_typeof(b >> 1), \
             pg_typeof(b # B'011'), pg_typeof(b || b), pg_typeof(v || b) FROM tb",
            "bit|bit|bit|bit|bit|bit varying|bit varying\n",
        ),
        (
            "SELECT pg_typeof(substring(b FROM 1 FOR 2)), pg_typeof(substring(v FROM 1 FOR 1)), \
             pg_typeof(overlay(b PLACING B'1' FROM 1)), pg_typeof(set_bit(b, 0, 1)), \
             pg_typeof(substring(y FROM 1 FOR 1)), pg_typeof(set_byte(y, 0, 1)) FROM tb",
            "bit|bit|bit|bit|bytea|bytea\n",
        ),
        (
            "SELECT pg_typeof(coalesce(b, B'000')), pg_typeof(coalesce(v, b)) FROM tb",
            "bit|bit varying\n",
        ),
        (
            "SELECT b # B'011', b << 1, ~v, overlay(y PLACING '\\x00' FROM 1), coalesce(b, B'000') FROM tb",
            "110|010|00|\\x0002|101\n",
        ),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    for (sql, want) in [
        (
            "SELECT substr(b, 1, 2) FROM tb",
            "function substr(bit, integer, integer) does not exist",
        ),
        (
            "SELECT substr(v, 1, 1) FROM tb",
            "function substr(bit varying, integer, integer) does not exist",
        ),
        (
            "SELECT pg_typeof(CASE WHEN true THEN b END), pg_typeof(max(b)) FROM tb",
            "function max(bit) does not exist",
        ),
    ] {
        let e = err(&mut s, sql);
        assert!(e.contains(want), "{sql}: {e}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
