//! 9.2.0 — an enum column's default names the enum as the search path
//! needs it.
//!
//! SPG wrote the default's text once, when the column was made, as the
//! enum's name with its schema only outside `public`. `pg_get_expr` and
//! `information_schema.columns` then printed `'p'::t` where an earlier
//! schema on the path has a `t` of its own, or the path is empty as
//! `pg_dump` runs it, and `'x'::s.st` where `s` is on the path.
//! PostgreSQL 18.6 writes the name bare exactly where the path finds that
//! type. Each state is read again after the server is killed, and after a
//! checkpoint and another kill.

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const ADBIN: &str = "SELECT string_agg(pg_get_expr(adbin, adrelid), ',' ORDER BY adrelid) \
                     FROM pg_catalog.pg_attrdef";
const INFO: &str = "SELECT string_agg(column_default, ',' ORDER BY table_name) \
                    FROM information_schema.columns WHERE table_name IN ('d3', 'd4')";

#[test]
fn an_enum_default_is_written_as_the_path_finds_the_enum() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE t AS ENUM ('p', 'q')",
        "CREATE TABLE d3 (c t DEFAULT 'p')",
        "CREATE SCHEMA s",
        "CREATE TYPE s.st AS ENUM ('x')",
        "CREATE TABLE d4 (c s.st DEFAULT 'x')",
        "CREATE SCHEMA early",
        "CREATE TYPE early.t AS ENUM ('x')",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        for (path, shown) in [
            ("DEFAULT", "'p'::t,'x'::s.st"),
            ("s, public", "'p'::t,'x'::st"),
            ("early, public", "'p'::public.t,'x'::s.st"),
            ("''", "'p'::public.t,'x'::s.st"),
        ] {
            ok(s, &format!("SET search_path = {path}"));
            assert_eq!(one(s, ADBIN), shown, "pg_attrdef under {path}");
            assert_eq!(one(s, INFO), shown, "information_schema under {path}");
        }
        ok(s, "RESET search_path");
    });
    child.kill().unwrap();
    child.wait().unwrap();
}
