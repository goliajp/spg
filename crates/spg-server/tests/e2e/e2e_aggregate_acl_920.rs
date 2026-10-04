//! 9.2.0 — a user aggregate's privileges are a function's: granted with
//! `GRANT … ON FUNCTION` and `ON ALL FUNCTIONS IN SCHEMA`, shown in
//! `pg_proc.proacl`, asked of a caller, following the owner, counted when a
//! role is dropped and taken by `DROP OWNED`, as on PostgreSQL.
//!
//! An aggregate had no ACL: the GRANT said it did not exist, `proacl` was
//! NULL, and anyone could call it. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

const ACLS: &str = "SELECT string_agg(proname || ':' || coalesce(proacl::text, '-'), ' ' \
                    ORDER BY proname) FROM pg_proc WHERE pronamespace = 'sa'::regnamespace";

#[test]
fn an_aggregate_is_granted_shown_and_asked_as_a_function_is() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE cja",
        "CREATE SCHEMA sa",
        "GRANT USAGE ON SCHEMA sa TO cja",
        "CREATE AGGREGATE sa.ag(int) (sfunc = int4pl, stype = int)",
        "CREATE AGGREGATE sa.ag2(int) (sfunc = int4pl, stype = int)",
        "CREATE TABLE sa.t (a int)",
        "INSERT INTO sa.t VALUES (1), (2)",
        "GRANT SELECT ON sa.t TO cja",
    ] {
        ok(&mut s, sql);
    }
    let me = one(&mut s, "SELECT current_user");
    assert_eq!(one(&mut s, ACLS), "ag:- ag2:-");
    ok(&mut s, "REVOKE EXECUTE ON FUNCTION sa.ag(int) FROM PUBLIC");
    ok(
        &mut s,
        "REVOKE ALL ON ALL FUNCTIONS IN SCHEMA sa FROM PUBLIC",
    );
    assert_eq!(
        one(&mut s, ACLS),
        format!("ag:{{{me}=X/{me}}} ag2:{{{me}=X/{me}}}")
    );
    ok(&mut s, "SET ROLE cja");
    assert_eq!(
        err(&mut s, "SELECT sa.ag(a) FROM sa.t"),
        "42501 permission denied for aggregate ag"
    );
    assert_eq!(
        err(&mut s, "SELECT sa.ag(a) OVER () FROM sa.t"),
        "42501 permission denied for function ag"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT has_function_privilege('sa.ag(int)', 'execute')"
        ),
        "f"
    );
    ok(&mut s, "RESET ROLE");
    ok(&mut s, "GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA sa TO cja");
    ok(
        &mut s,
        "GRANT EXECUTE ON FUNCTION sa.ag2(int) TO cja WITH GRANT OPTION",
    );
    assert_eq!(
        one(&mut s, ACLS),
        format!("ag:{{{me}=X/{me},cja=X/{me}}} ag2:{{{me}=X/{me},cja=X*/{me}}}")
    );
    ok(&mut s, "SET ROLE cja");
    assert_eq!(one(&mut s, "SELECT sa.ag(a), sa.ag2(a) FROM sa.t"), "3|3");
    assert_eq!(
        one(
            &mut s,
            "SELECT has_function_privilege('sa.ag(int)', 'execute')"
        ),
        "t"
    );
    ok(&mut s, "RESET ROLE");
    ok(&mut s, "REVOKE ALL ON FUNCTION sa.ag(int) FROM cja");
    ok(&mut s, "ALTER AGGREGATE sa.ag(int) OWNER TO cja");
    assert_eq!(
        one(&mut s, ACLS),
        format!("ag:{{cja=X/cja}} ag2:{{{me}=X/{me},cja=X*/{me}}}")
    );
    // a call needs USAGE on the aggregate's schema too
    for sql in [
        "CREATE TABLE pt (a int)",
        "INSERT INTO pt VALUES (1), (2)",
        "GRANT SELECT ON pt TO cja",
        "REVOKE USAGE ON SCHEMA sa FROM cja",
        "SET ROLE cja",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err(&mut s, "SELECT sa.ag2(a) FROM pt"),
        "42501 permission denied for schema sa"
    );
    let _ = child.kill();
}

#[test]
fn an_aggregates_grants_count_when_a_role_goes() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE cjb",
        "CREATE SCHEMA sa",
        "CREATE AGGREGATE sa.ag(int) (sfunc = int4pl, stype = int)",
        "GRANT EXECUTE ON FUNCTION sa.ag(int) TO cjb",
    ] {
        ok(&mut s, sql);
    }
    let me = one(&mut s, "SELECT current_user");
    assert_eq!(
        err_detail(&mut s, "DROP ROLE cjb"),
        (
            "2BP01 role \"cjb\" cannot be dropped because some objects depend on it".into(),
            "privileges for function sa.ag(integer)".into()
        )
    );
    ok(&mut s, "ALTER AGGREGATE sa.ag(int) RENAME TO ag3");
    ok(
        &mut s,
        "ALTER DEFAULT PRIVILEGES REVOKE EXECUTE ON FUNCTIONS FROM PUBLIC",
    );
    ok(
        &mut s,
        "CREATE AGGREGATE sa.ag4(int) (sfunc = int4pl, stype = int)",
    );
    assert_eq!(
        one(&mut s, ACLS),
        format!("ag3:{{=X/{me},{me}=X/{me},cjb=X/{me}}} ag4:{{{me}=X/{me}}}")
    );
    ok(
        &mut s,
        "ALTER DEFAULT PRIVILEGES GRANT EXECUTE ON FUNCTIONS TO PUBLIC",
    );
    ok(&mut s, "DROP OWNED BY cjb");
    ok(&mut s, "DROP ROLE cjb");
    ok(&mut s, "DROP AGGREGATE sa.ag4(int)");
    ok(
        &mut s,
        "CREATE AGGREGATE sa.ag4(int) (sfunc = int4pl, stype = int)",
    );
    assert_eq!(
        one(&mut s, ACLS),
        format!("ag3:{{=X/{me},{me}=X/{me}}} ag4:-")
    );
    // an aggregate a role owns goes with DROP OWNED
    ok(&mut s, "CREATE ROLE cjd");
    ok(&mut s, "ALTER AGGREGATE sa.ag4(int) OWNER TO cjd");
    ok(&mut s, "DROP OWNED BY cjd");
    assert_eq!(
        one(&mut s, "SELECT count(*) FROM pg_proc WHERE proname = 'ag4'"),
        "0"
    );
    let _ = child.kill();
}
