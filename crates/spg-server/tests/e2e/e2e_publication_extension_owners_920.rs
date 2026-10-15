//! 9.2.0 — a publication and an extension have an owner: the role that
//! created one, or the one `ALTER PUBLICATION … OWNER TO` gave it to. Only
//! the owner may rename or drop it; any role could drop either, `ALTER
//! PUBLICATION … OWNER TO / RENAME TO` was a syntax error, and both owners
//! read as the bootstrap superuser. A publication without FOR publishes
//! no table, where SPG published all. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn only_the_owner_alters_or_drops_a_publication_or_an_extension() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE r1",
        "CREATE ROLE r2",
        "CREATE PUBLICATION p FOR ALL TABLES",
        "CREATE PUBLICATION p2",
        "ALTER PUBLICATION p2 OWNER TO r1",
        "CREATE EXTENSION pg_trgm",
    ] {
        ok(&mut s, sql);
    }
    let check = |s: &mut std::net::TcpStream| {
        assert_eq!(
            one(
                s,
                "SELECT pubname, CASE WHEN pg_get_userbyid(pubowner) = current_user THEN 'creator' \
                 ELSE pg_get_userbyid(pubowner)::text END, puballtables FROM pg_publication ORDER BY 1"
            ),
            "p|creator|t,p2|r1|f"
        );
        assert_eq!(
            one(
                s,
                "SELECT pg_get_userbyid(extowner) = current_user FROM pg_extension WHERE extname = 'pg_trgm'"
            ),
            "t"
        );
    };
    let child = across_restarts(&dir, child, check);
    let mut s = crate::e2e_drop_column_920::reconnect(&dir);
    ok(&mut s, "SET ROLE r2");
    for (sql, message) in [
        ("DROP PUBLICATION p2", "must be owner of publication p2"),
        (
            "ALTER PUBLICATION p2 RENAME TO p3",
            "must be owner of publication p2",
        ),
        (
            "DROP EXTENSION pg_trgm",
            "must be owner of extension pg_trgm",
        ),
    ] {
        let (_, got, _) = refused(&mut s, sql);
        assert_eq!(got, message, "{sql}");
    }
    // a role gives a publication away only to a role it can become that
    // may create in the database, and one of all tables to a superuser
    for sql in [
        "RESET ROLE",
        "CREATE ROLE r3 SUPERUSER",
        "GRANT r2 TO r1",
        "ALTER PUBLICATION p OWNER TO r1",
        "SET ROLE r1",
    ] {
        ok(&mut s, sql);
    }
    for (sql, message) in [
        (
            "ALTER PUBLICATION p OWNER TO r3",
            "must be able to SET ROLE \"r3\"",
        ),
        (
            "ALTER PUBLICATION p2 OWNER TO r2",
            "permission denied for database",
        ),
    ] {
        let (_, got, _) = refused(&mut s, sql);
        assert!(got.starts_with(message), "{sql}: {got}");
    }
    for sql in [
        "RESET ROLE",
        "ALTER PUBLICATION p2 RENAME TO p3",
        "SET ROLE r1",
        "DROP PUBLICATION p3",
        "RESET ROLE",
        "DROP EXTENSION pg_trgm",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT pubname FROM pg_publication"), "p");
    let mut child = child;
    child.kill().unwrap();
    child.wait().unwrap();
}
