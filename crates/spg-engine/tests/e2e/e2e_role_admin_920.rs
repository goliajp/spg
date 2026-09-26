//! 9.2.0 — role management needs a superuser, as it does in PostgreSQL 18
//! for a role without CREATEROLE or the ADMIN option (SPG records
//! neither).
//!
//! Nothing was checked. An authenticated `readwrite` account could `SET
//! ROLE` to any superuser and was one from then on, create a SUPERUSER
//! role and log in as it, change a superuser's password and log in with
//! it, grant itself a superuser role and drop any role.

use spg_engine::{Engine, QueryResult};

fn err(e: &mut Engine, sql: &str) -> String {
    let err = e.execute(sql).expect_err(sql);
    let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
    format!("{code} {msg}")
}

fn one(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x:?}")) {
        QueryResult::Rows { rows, .. } => spg_engine::eval::value_to_text(&rows[0].values[0]),
        other => panic!("{sql}: {other:?}"),
    }
}

fn engine_logged_in_as(user: &str) -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE ROLE boss SUPERUSER LOGIN PASSWORD 'bosspw'",
        "CREATE USER lo WITH PASSWORD 'lopw' ROLE 'readwrite'",
        "CREATE ROLE other LOGIN PASSWORD 'otherpw'",
        "CREATE ROLE grp",
        "GRANT grp TO lo",
    ] {
        e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x:?}"));
    }
    e.set_session_user(user);
    e.set_session_authenticated();
    e
}

const ROLES: &str = "SELECT string_agg(rolname || ':' || rolsuper, ',' ORDER BY rolname) \
                     FROM pg_roles WHERE rolname IN ('boss', 'lo', 'other', 'grp', 'evil')";
const MEMBERS: &str = "SELECT count(*) FROM pg_auth_members";

#[test]
fn a_role_without_createrole_manages_no_other_role() {
    let mut e = engine_logged_in_as("lo");
    let (roles, members) = (one(&mut e, ROLES), one(&mut e, MEMBERS));
    let create = "42501 permission denied to create role DETAIL: Only roles with the CREATEROLE attribute may create roles.";
    let drop = "42501 permission denied to drop role DETAIL: Only roles with the CREATEROLE attribute and the ADMIN option on the target roles may drop roles.";
    let alter_super = "42501 permission denied to alter role DETAIL: Only roles with the SUPERUSER attribute may alter roles with the SUPERUSER attribute.";
    for (sql, want) in [
        (
            "SET ROLE boss",
            "42501 permission denied to set role \"boss\"",
        ),
        (
            "SET ROLE other",
            "42501 permission denied to set role \"other\"",
        ),
        ("CREATE ROLE evil SUPERUSER LOGIN PASSWORD 'e'", create),
        ("CREATE ROLE other", create),
        ("DROP ROLE boss", drop),
        ("DROP ROLE IF EXISTS nosuchrole", drop),
        ("ALTER ROLE boss PASSWORD 'stolen'", alter_super),
        (
            "ALTER ROLE other PASSWORD 'stolen'",
            "42501 permission denied to alter role DETAIL: To change another role's password, the current user must have the CREATEROLE attribute and the ADMIN option on the role.",
        ),
        ("ALTER ROLE boss SET search_path = lo", alter_super),
        (
            "ALTER ROLE other SET work_mem = '8MB'",
            "42501 permission denied to alter role DETAIL: Only roles with the CREATEROLE attribute and the ADMIN option on role \"other\" may alter this role.",
        ),
        (
            "ALTER ROLE ALL SET work_mem = '8MB'",
            "42501 permission denied to alter setting DETAIL: Only roles with the SUPERUSER attribute may alter settings globally.",
        ),
        (
            "GRANT boss TO lo",
            "42501 permission denied to grant role \"boss\" DETAIL: Only roles with the SUPERUSER attribute may grant roles with the SUPERUSER attribute.",
        ),
        (
            "GRANT other TO lo",
            "42501 permission denied to grant role \"other\" DETAIL: Only roles with the ADMIN option on role \"other\" may grant this role.",
        ),
        (
            "REVOKE grp FROM lo",
            "42501 permission denied to revoke role \"grp\" DETAIL: Only roles with the ADMIN option on role \"grp\" may revoke this role.",
        ),
        (
            "ALTER ROLE nosuchrole PASSWORD 'x'",
            "42704 role \"nosuchrole\" does not exist",
        ),
    ] {
        assert_eq!(err(&mut e, sql), want, "{sql}");
    }
    assert_eq!(one(&mut e, "SELECT current_user"), "lo");
    assert_eq!(one(&mut e, ROLES), roles);
    assert_eq!(one(&mut e, MEMBERS), members);
    // Its own password and settings, and a role it is a member of.
    for sql in [
        "ALTER ROLE lo PASSWORD 'lopw2'",
        "ALTER ROLE lo SET work_mem = '8MB'",
        "SET ROLE grp",
    ] {
        e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x:?}"));
    }
    assert_eq!(one(&mut e, "SELECT current_user"), "grp");
    assert_eq!(
        err(&mut e, "ALTER ROLE lo PASSWORD 'lopw3'"),
        "42501 permission denied to alter role DETAIL: To change another role's password, the current user must have the CREATEROLE attribute and the ADMIN option on the role."
    );
    e.execute("RESET ROLE").unwrap();
    assert_eq!(one(&mut e, "SELECT current_user"), "lo");
}

#[test]
fn a_superuser_login_sets_any_role_and_manages_as_the_role_it_set() {
    let mut e = engine_logged_in_as("boss");
    e.execute("SET ROLE lo").unwrap();
    // The session user decides SET ROLE; the current one, the rest.
    e.execute("SET ROLE other").unwrap();
    assert_eq!(
        err(&mut e, "CREATE ROLE evil"),
        "42501 permission denied to create role DETAIL: Only roles with the CREATEROLE attribute may create roles."
    );
    e.execute("RESET ROLE").unwrap();
    e.execute("CREATE ROLE evil").unwrap();
    e.execute("DROP ROLE evil").unwrap();
}
