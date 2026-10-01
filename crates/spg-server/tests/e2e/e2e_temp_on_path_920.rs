//! 9.2.0 — a temporary relation is made whatever schema the search path
//! starts with.
//!
//! With a schema other than `public` first on the path, every `CREATE
//! TEMP …` failed with `schema "__spg_temp_<n>__s3" does not exist`: the
//! name was placed in that schema before the temporary prefix went on.
//! Expected values are PostgreSQL 18.6's for the same statements.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_temporary_relation_is_made_under_any_search_path() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s3",
        "SET search_path TO s3, public",
        "CREATE TEMP TABLE tt (a int)",
        "INSERT INTO tt VALUES (1)",
        "CREATE TEMP SEQUENCE ts",
        "CREATE TEMP VIEW tv AS SELECT 2 AS a",
        "CREATE TEMP TABLE ta AS SELECT 3 AS a",
        "CREATE TABLE tt (b int)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT * FROM tt", "1"),
        ("SELECT nextval('ts')", "1"),
        ("SELECT * FROM tv", "2"),
        ("SELECT * FROM ta", "3"),
        ("SELECT 'tt'::regclass, 'tv'::regclass", "tt|tv"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    assert_eq!(ok(&mut s, "SELECT * FROM s3.tt").len(), 0);
    for sql in [
        "CREATE TEMP TABLE s3.x (a int)",
        "CREATE TEMP TABLE public.y (a int)",
        "CREATE TEMP VIEW s3.v AS SELECT 1",
        "CREATE TEMP SEQUENCE s3.q",
        "CREATE TEMP TABLE s3.tb AS SELECT 1",
    ] {
        assert_eq!(
            err(&mut s, sql),
            "42P16 cannot create temporary relation in non-temporary schema",
            "{sql}"
        );
    }
    ok(&mut s, "SET search_path TO s3");
    ok(&mut s, "CREATE TEMP TABLE tt2 (a int)");
    assert_eq!(one(&mut s, "SELECT count(*) FROM tt2"), "0");
    child.kill().unwrap();
    child.wait().unwrap();
}
