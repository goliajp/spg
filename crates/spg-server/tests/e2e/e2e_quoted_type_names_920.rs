//! 9.2.0 — a quoted type name keeps its case: `"Pt"`, `"Md"` and `"Dm"`
//! made by CREATE TYPE / DOMAIN are reached by the same spelling in a cast
//! and a column definition, and shown quoted. SPG folded the quoted name
//! to `pt` and refused every use of the type it had just made. Expected
//! values are PostgreSQL 18.6's.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_quoted_type_name_keeps_its_case() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE \"Pt\" AS (x int)",
        "CREATE TYPE \"Md\" AS ENUM ('a')",
        "CREATE DOMAIN \"Dm\" AS int",
        "CREATE TABLE u (d \"Pt\", e \"Md\", f \"Dm\")",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT pg_typeof(ROW(2)::\"Pt\"), pg_typeof('a'::\"Md\"), pg_typeof(1::\"Dm\")",
            "\"Pt\"|\"Md\"|\"Dm\"\n",
        ),
        (
            "SELECT format_type(atttypid, atttypmod) FROM pg_attribute WHERE attrelid = 'u'::regclass AND attnum > 0 ORDER BY attnum",
            "\"Pt\"\n\"Md\"\n\"Dm\"\n",
        ),
        (
            "SELECT '\"Pt\"'::regtype, '\"Md\"'::regtype, '\"Dm\"'::regtype",
            "\"Pt\"|\"Md\"|\"Dm\"\n",
        ),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
