//! 9.2.0 — a CASE or COALESCE whose branches are cast to a user type, as
//! on PostgreSQL 18.6: `CASE WHEN … THEN 'ok'::mood ELSE 'bad'::mood END`
//! is a mood (it compares by the enum's order and `pg_typeof` names it),
//! an untyped branch is read as a label of it and refused when it is not
//! one, and a domain's branches resolve to its base type without its
//! checks. SPG cast the taken branch to the hint without the catalog and
//! refused every such expression with `type "mood" does not exist`.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_case_over_user_types_takes_their_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE mood AS ENUM ('ok', 'bad')",
        "CREATE TABLE t (a mood, n int)",
        "INSERT INTO t SELECT CASE WHEN i % 2 = 0 THEN 'ok'::mood ELSE 'bad'::mood END, i \
         FROM generate_series(1, 4) i",
        "CREATE DOMAIN pos AS int CHECK (VALUE > 0)",
        "CREATE DOMAIN short AS text CHECK (length(VALUE) < 3)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(&mut s, "SELECT a, count(*) FROM t GROUP BY a ORDER BY a"),
        ["ok|2", "bad|2"]
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT COALESCE(NULL, 'ok'::mood), COALESCE(NULL::mood, 'bad'), \
             CASE WHEN false THEN 'ok'::mood ELSE 'bad' END"
        ),
        "ok|bad|bad"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT pg_typeof(CASE WHEN true THEN 'ok'::mood ELSE 'bad' END), \
             pg_typeof(COALESCE(NULL, 'ok'::mood)), \
             CASE WHEN true THEN 'bad'::mood ELSE 'ok' END < 'ok'::mood, \
             COALESCE(NULL, 'bad'::mood) > 'ok'"
        ),
        "mood|mood|f|t"
    );
    // a domain's branches are its base type: no check runs
    assert_eq!(
        one(
            &mut s,
            "SELECT CASE WHEN true THEN '-5' ELSE 1::pos END, \
             CASE WHEN true THEN 'abcd' ELSE 'a'::short END"
        ),
        "-5|abcd"
    );
    for sql in [
        "SELECT CASE WHEN false THEN 'ok'::mood ELSE 'nope' END",
        "SELECT COALESCE(NULL, 'nope', 'ok'::mood)",
    ] {
        let r = refused(&mut s, sql);
        assert_eq!(
            (r.0.as_str(), r.1.as_str()),
            ("22P02", "invalid input value for enum mood: \"nope\""),
            "{sql}"
        );
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
