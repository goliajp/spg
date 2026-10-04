//! 9.2.0 — `none` and `public` are not role names, nor is an unquoted
//! CURRENT_USER where a role is made, nor anything starting `pg_`; `public`
//! where a role must exist names none; and the roles the system owns its
//! objects through cannot have them reassigned or dropped, as on PostgreSQL.
//!
//! `CREATE ROLE none` and `CREATE ROLE public` succeeded, after which
//! `GRANT … TO public` and `DROP OWNED BY public` meant two things. Expected
//! values are PostgreSQL 18.6's for the same statements.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const NONE: &str = "42939 role name \"none\" is reserved";
const PUBLIC: &str = "42939 role name \"public\" is reserved";
const NO_PUBLIC: &str = "42704 role \"public\" does not exist";

#[test]
fn none_and_public_are_not_role_names() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in [
        ("CREATE ROLE none", NONE),
        ("CREATE ROLE \"none\"", NONE),
        ("CREATE ROLE public", PUBLIC),
        ("CREATE USER \"public\"", PUBLIC),
        ("CREATE GROUP none", NONE),
        (
            "CREATE ROLE current_user",
            "42939 CURRENT_USER cannot be used as a role name here",
        ),
        (
            "CREATE ROLE session_user",
            "42939 SESSION_USER cannot be used as a role name here",
        ),
        ("CREATE ROLE pg_x", "42939 role name \"pg_x\" is reserved"),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "CREATE ROLE \"NONE\"");
    ok(&mut s, "CREATE ROLE \"current_user\"");
    ok(&mut s, "CREATE GROUP g");
    assert_eq!(
        one(
            &mut s,
            "SELECT rolcanlogin FROM pg_roles WHERE rolname = 'g'"
        ),
        "f"
    );
    ok(&mut s, "CREATE ROLE r");
    ok(&mut s, "CREATE TABLE t (a int)");
    for (sql, want) in [
        ("ALTER ROLE r RENAME TO public", PUBLIC),
        ("ALTER ROLE r RENAME TO none", NONE),
        ("ALTER ROLE none SET work_mem = '4MB'", NONE),
        ("ALTER ROLE public SET work_mem = '4MB'", NO_PUBLIC),
        ("DROP ROLE none", NONE),
        ("DROP ROLE IF EXISTS none", NONE),
        ("GRANT r TO none", NONE),
        ("GRANT r TO public", NO_PUBLIC),
        ("GRANT public TO r", NO_PUBLIC),
        ("GRANT SELECT ON t TO none", NONE),
        ("ALTER TABLE t OWNER TO none", NONE),
        ("ALTER TABLE t OWNER TO public", NO_PUBLIC),
        ("CREATE SCHEMA s AUTHORIZATION public", NO_PUBLIC),
        ("CREATE POLICY p ON t TO none USING (true)", NONE),
        (
            "ALTER DEFAULT PRIVILEGES FOR ROLE none GRANT SELECT ON TABLES TO r",
            NONE,
        ),
        ("DROP OWNED BY public", NO_PUBLIC),
        ("REASSIGN OWNED BY r TO public", NO_PUBLIC),
        ("REASSIGN OWNED BY none TO r", NONE),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "GRANT SELECT ON t TO public");
    ok(&mut s, "SET ROLE none");
    let _ = child.kill();
}

#[test]
fn the_systems_own_roles_keep_what_they_own() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE ROLE r");
    ok(&mut s, "REASSIGN OWNED BY r TO CURRENT_USER");
    let me = one(&mut s, "SELECT current_user");
    for (sql, verb) in [
        ("DROP OWNED BY CURRENT_USER", "drop"),
        ("DROP OWNED BY r, CURRENT_USER", "drop"),
        (
            "REASSIGN OWNED BY r, CURRENT_USER TO r",
            "reassign ownership of",
        ),
    ] {
        assert_eq!(
            err(&mut s, sql),
            format!(
                "2BP01 cannot {verb} objects owned by role {me} because they are required by \
                 the database system"
            ),
            "{sql}"
        );
    }
    assert_eq!(
        err(&mut s, "REASSIGN OWNED BY pg_monitor TO r"),
        "2BP01 cannot reassign ownership of objects owned by role pg_monitor because they \
         are required by the database system"
    );
    ok(&mut s, "DROP ROLE r");
    let _ = child.kill();
}
