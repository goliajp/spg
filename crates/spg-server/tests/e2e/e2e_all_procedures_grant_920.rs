//! 9.2.0 — `GRANT | REVOKE … ON ALL {FUNCTIONS | PROCEDURES | ROUTINES}
//! IN SCHEMA` reaches the routines of its kind, as on PostgreSQL 18.6
//! (measured): PROCEDURES only the procedures, FUNCTIONS every routine
//! that is not a procedure, aggregates among them, ROUTINES all of them.
//! SPG answered PROCEDURES and changed nothing, and FUNCTIONS changed
//! the procedures too.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const ACLS: &str = "SELECT string_agg(n.nspname || '.' || proname || ':' \
     || coalesce(proacl::text, '-'), ' ' ORDER BY n.nspname, proname) \
     FROM pg_proc p JOIN pg_namespace n ON n.oid = pronamespace \
     WHERE nspname IN ('ap1', 'ap2')";

#[test]
fn an_all_in_schema_grant_reaches_its_kind_of_routine() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let me = one(&mut s, "SELECT current_user");
    for sql in [
        "CREATE ROLE apr NOLOGIN",
        "CREATE SCHEMA ap1",
        "CREATE PROCEDURE ap1.p() LANGUAGE sql AS 'SELECT 1'",
        "CREATE FUNCTION ap1.f() RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "CREATE AGGREGATE ap1.agg(int) (sfunc = int4pl, stype = int)",
        "CREATE SCHEMA ap2",
        "CREATE PROCEDURE ap2.p() LANGUAGE sql AS 'SELECT 1'",
        "CREATE FUNCTION ap2.f() RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "CREATE AGGREGATE ap2.agg(int) (sfunc = int4pl, stype = int)",
    ] {
        ok(&mut s, sql);
    }
    let own = format!("{me}=X/{me}");
    let apr = format!("apr=X/{me}");
    let public = format!("=X/{me}");
    for (sql, want) in [
        (
            "REVOKE EXECUTE ON ALL PROCEDURES IN SCHEMA ap1 FROM PUBLIC",
            format!("ap1.agg:- ap1.f:- ap1.p:{{{own}}} ap2.agg:- ap2.f:- ap2.p:-"),
        ),
        (
            "GRANT EXECUTE ON ALL PROCEDURES IN SCHEMA ap1, ap2 TO apr",
            format!(
                "ap1.agg:- ap1.f:- ap1.p:{{{own},{apr}}} ap2.agg:- ap2.f:- \
                 ap2.p:{{{public},{own},{apr}}}"
            ),
        ),
        (
            "REVOKE EXECUTE ON ALL FUNCTIONS IN SCHEMA ap2 FROM PUBLIC",
            format!(
                "ap1.agg:- ap1.f:- ap1.p:{{{own},{apr}}} ap2.agg:{{{own}}} ap2.f:{{{own}}} \
                 ap2.p:{{{public},{own},{apr}}}"
            ),
        ),
        (
            "REVOKE ALL ON ALL ROUTINES IN SCHEMA ap1, ap2 FROM apr",
            format!(
                "ap1.agg:{{{public},{own}}} ap1.f:{{{public},{own}}} ap1.p:{{{own}}} \
                 ap2.agg:{{{own}}} ap2.f:{{{own}}} ap2.p:{{{public},{own}}}"
            ),
        ),
    ] {
        ok(&mut s, sql);
        assert_eq!(one(&mut s, ACLS), want, "{sql}");
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT has_function_privilege('public', 'ap1.p()', 'execute')::text \
             || has_function_privilege('public', 'ap2.p()', 'execute')::text \
             || has_function_privilege('public', 'ap2.f()', 'execute')::text"
        ),
        "falsetruefalse"
    );
    let _ = child.kill();
}
