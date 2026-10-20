//! 9.2.0 — a cast to a user type in a SELECT run outside a transaction
//! names the type the search path or the written schema reaches, as on
//! PostgreSQL 18.6. Such a SELECT takes the read path, which did not bind
//! the type's name: `enum_range(NULL::public.en)`, and `NULL::en` for a
//! type in a schema other than public, answered NULL. Bound to its stored
//! key, public's type was read again as the one ahead of it on the path.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_read_reaches_the_type_its_cast_names() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE en AS ENUM ('a', 'b')",
        "CREATE SCHEMA sa",
        "CREATE TYPE sa.en AS ENUM ('x', 'y')",
    ] {
        ok(&mut s, sql);
    }
    let cases = [
        ("SELECT enum_range(NULL::en)", "{a,b}"),
        ("SELECT enum_range(NULL::public.en)", "{a,b}"),
        ("SELECT enum_first(NULL::sa.en)", "x"),
        ("SET search_path = sa", ""),
        ("SELECT enum_range(NULL::en)", "{x,y}"),
        // public's type, with another of its name ahead of it on the path
        ("SET search_path = sa, public", ""),
        ("SELECT 'b'::public.en, 'x'::en", "b|x"),
        (
            "SELECT enum_range(NULL::public.en), enum_last(NULL::public.en)",
            "{a,b}|b",
        ),
        (
            "SELECT pg_typeof(CASE WHEN true THEN 'a'::public.en END)",
            "public.en",
        ),
        ("SELECT pg_catalog.set_config('search_path', '', false)", ""),
        ("SELECT pg_catalog.enum_range(NULL::public.en)", "{a,b}"),
        ("SELECT pg_catalog.enum_first(NULL::public.en)", "a"),
    ];
    for in_tx in [false, true] {
        ok(&mut s, "RESET search_path");
        if in_tx {
            ok(&mut s, "BEGIN");
        }
        for (sql, want) in cases {
            assert_eq!(one(&mut s, sql), want, "{sql} (in a transaction: {in_tx})");
        }
        if in_tx {
            ok(&mut s, "COMMIT");
        }
    }
    let _ = child.kill();
}
