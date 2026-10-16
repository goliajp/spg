//! 9.2.0 — a varchar array beside a text array or a string concatenates
//! as an array of the left operand's type, as on PostgreSQL 18.6.
//!
//! `v || t` over a `varchar[]` and a `text[]` column joined their text
//! forms into one string (`{a}{b}`), so subscripts, `array_length` and
//! `unnest` over it failed, and `pg_typeof` answered `text[]` where the
//! left operand is a varchar array. Expected values are PostgreSQL 18.6's
//! for the same statements.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_varchar_array_concatenates_as_the_left_operand_s_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE tv (v varchar[], t text[], w varchar(5)[])",
        "INSERT INTO tv VALUES (ARRAY['a'], ARRAY['b'], ARRAY['w'])",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT v || t FROM tv", "{a,b}"),
        ("SELECT (v || t)[2] FROM tv", "b"),
        ("SELECT array_length(v || t, 1) FROM tv", "2"),
        ("SELECT array_to_string(v || t, '-') FROM tv", "a-b"),
        ("SELECT w || t FROM tv", "{w,b}"),
        ("SELECT array_append(v, 'z') FROM tv", "{a,z}"),
        ("SELECT pg_typeof(v || t) FROM tv", "character varying[]"),
        ("SELECT pg_typeof(t || v) FROM tv", "text[]"),
        (
            "SELECT pg_typeof(v || 'c'::text) FROM tv",
            "character varying[]",
        ),
        ("SELECT pg_typeof('c'::text || v) FROM tv", "text[]"),
        ("SELECT 'c'::varchar || t FROM tv", "{c,b}"),
        (
            "SELECT pg_typeof('c'::varchar || t) FROM tv",
            "character varying[]",
        ),
        (
            "SELECT pg_typeof(ARRAY['a'::varchar] || ARRAY['b'::text])",
            "character varying[]",
        ),
        (
            "SELECT pg_typeof(ARRAY['b'::text] || ARRAY['a'::varchar])",
            "text[]",
        ),
        (
            "SELECT pg_typeof(array_append(ARRAY['a'::varchar], 'b'::text))",
            "character varying[]",
        ),
        (
            "SELECT pg_typeof(array_prepend('x'::text, ARRAY['a'::varchar]))",
            "text[]",
        ),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
    assert_eq!(ok(&mut s, "SELECT unnest(v || t) FROM tv"), ["a", "b"]);
    child.kill().unwrap();
    child.wait().unwrap();
}
