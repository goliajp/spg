//! 9.2.0 — a large object has an owner and privileges: the creating role
//! owns it, reading takes SELECT and writing UPDATE, and unlinking it or
//! giving it away takes being its owner. Any role could read, write and
//! unlink any large object, `GRANT … ON LARGE OBJECT` and `ALTER LARGE
//! OBJECT … OWNER TO` were accepted and kept nothing, and
//! `pg_largeobject_metadata` named the bootstrap superuser with no list.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

const META: &str = "SELECT oid, CASE WHEN pg_get_userbyid(lomowner) = current_user THEN 'creator' \
                    ELSE pg_get_userbyid(lomowner)::text END, \
                    replace(lomacl::text, current_user || '=', 'creator=') \
                    FROM pg_largeobject_metadata ORDER BY 1";

fn refuses(s: &mut std::net::TcpStream, sql: &str, message: &str) {
    let (_, got, _) = refused(s, sql);
    assert_eq!(got, message, "{sql}");
}

#[test]
fn a_large_object_is_its_owners_and_granted_by_them() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE r1",
        "CREATE ROLE r2",
        "SELECT lo_from_bytea(4242, 'hello')",
        "SET ROLE r2",
    ] {
        ok(&mut s, sql);
    }
    let denied = "permission denied for large object 4242";
    refuses(&mut s, "SELECT lo_get(4242)", denied);
    refuses(&mut s, "SELECT lo_put(4242, 0, 'J')", denied);
    refuses(
        &mut s,
        "SELECT lo_unlink(4242)",
        "must be owner of large object 4242",
    );
    // a server file is a superuser's, after SET ROLE too
    refuses(
        &mut s,
        "SELECT lo_import('/nonexistent/x')",
        "permission denied for function lo_import",
    );
    refuses(
        &mut s,
        "SELECT lo_export(4242, '/nonexistent/y')",
        "permission denied for function lo_export",
    );
    ok(&mut s, "BEGIN");
    refuses(&mut s, "SELECT lo_open(4242, 262144)", denied);
    for sql in [
        "ROLLBACK",
        "RESET ROLE",
        "GRANT SELECT ON LARGE OBJECT 4242 TO r2",
        "SET ROLE r2",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT lo_get(4242)"), "\\x68656c6c6f");
    refuses(&mut s, "SELECT lo_put(4242, 0, 'J')", denied);
    for sql in [
        "RESET ROLE",
        "GRANT UPDATE ON LARGE OBJECT 4242 TO r2",
        "SET ROLE r2",
        "SELECT lo_put(4242, 0, 'J')",
        "RESET ROLE",
        "ALTER LARGE OBJECT 4242 OWNER TO r1",
        "SET ROLE r1",
        "SELECT lo_create(5555)",
        "SET ROLE r2",
    ] {
        ok(&mut s, sql);
    }
    refuses(
        &mut s,
        "SELECT lo_unlink(5555)",
        "must be owner of large object 5555",
    );
    refuses(
        &mut s,
        "ALTER LARGE OBJECT 5555 OWNER TO r2",
        "must be owner of large object 5555",
    );
    ok(&mut s, "RESET ROLE");
    refuses(
        &mut s,
        "GRANT SELECT ON LARGE OBJECT 9999 TO r2",
        "large object 9999 does not exist",
    );
    refuses(
        &mut s,
        "GRANT USAGE ON LARGE OBJECT 4242 TO r2",
        "invalid privilege type USAGE for large object",
    );
    let child = across_restarts(&dir, child, |s| {
        assert_eq!(one(s, META), "4242|r1|{r1=rw/r1,r2=rw/r1},5555|r1|NULL");
        assert_eq!(one(s, "SELECT lo_get(4242)"), "\\x4a656c6c6f");
    });
    let mut s = crate::e2e_drop_column_920::reconnect(&dir);
    assert_eq!(
        err_detail(&mut s, "DROP ROLE r2"),
        (
            String::from("2BP01 role \"r2\" cannot be dropped because some objects depend on it"),
            String::from("privileges for large object 4242")
        )
    );
    for sql in [
        "SET ROLE r1",
        "SELECT lo_unlink(4242)",
        "RESET ROLE",
        "DROP ROLE r2",
    ] {
        ok(&mut s, sql);
    }
    // DROP OWNED takes a role's large objects and publications along
    for sql in [
        "CREATE PUBLICATION pr",
        "ALTER PUBLICATION pr OWNER TO r1",
        "DROP OWNED BY r1",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT count(*) FROM pg_publication"), "0");
    // an object made again under an unlinked one's oid starts afresh
    ok(&mut s, "SELECT lo_from_bytea(4242, 'z')");
    assert_eq!(one(&mut s, META), "4242|creator|NULL");
    let mut child = child;
    child.kill().unwrap();
    child.wait().unwrap();
}
