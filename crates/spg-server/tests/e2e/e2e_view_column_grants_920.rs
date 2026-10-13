//! 9.2.0 — privileges on a view's columns: `GRANT SELECT (a) ON v` lets a
//! role read `a` of the view and nothing else of it, as PostgreSQL 18.6
//! does; the grant shows in `pg_attribute.attacl`,
//! `has_column_privilege` and `information_schema.column_privileges`,
//! follows the view's owner, keeps a role from being dropped, goes with
//! a REVOKE on the view, and survives a restart. SPG refused the GRANT
//! with `relation "v" does not exist`.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::{across_restarts, err, start};
use crate::e2e_table_locks_920::unique_dir;

const ACL: &str = "SELECT attname, replace(attacl::text, '/' || current_user, '/me') FROM pg_attribute WHERE attrelid = 'v'::regclass AND attnum > 0 ORDER BY attnum";

#[test]
fn a_view_column_can_be_granted() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int, b int)",
        "INSERT INTO t VALUES (1, 2)",
        "CREATE VIEW v AS SELECT a, b FROM t",
        "CREATE ROLE ru LOGIN",
        "CREATE ROLE ow",
        "GRANT SELECT (a) ON v TO ru",
        "GRANT UPDATE (b) ON v TO ru WITH GRANT OPTION",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(rows(&mut s, ACL), "a|{ru=r/me}\nb|{ru=w*/me}\n");
    assert_eq!(
        rows(
            &mut s,
            "SELECT has_column_privilege('ru', 'v', 'a', 'SELECT'), has_column_privilege('ru', 'v', 'b', 'SELECT')"
        ),
        "t|f\n"
    );
    assert_eq!(
        rows(
            &mut s,
            "SELECT column_name, privilege_type, is_grantable FROM information_schema.column_privileges WHERE table_name = 'v' AND grantee = 'ru' ORDER BY 1"
        ),
        "a|SELECT|NO\nb|UPDATE|YES\n"
    );
    ok(&mut s, "SET ROLE ru");
    assert_eq!(rows(&mut s, "SELECT a FROM v"), "1\n");
    assert!(err(&mut s, "SELECT b FROM v").contains("permission denied for view v"));
    ok(&mut s, "RESET ROLE");
    assert!(
        err(&mut s, "DROP ROLE ru").contains("cannot be dropped because some objects depend on it")
    );
    ok(&mut s, "ALTER VIEW v OWNER TO ow");
    drop(s);
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(rows(s, ACL), "a|{ru=r/ow}\nb|{ru=w*/ow}\n");
    });
    let mut s = crate::e2e_drop_column_920::reconnect(&dir);
    ok(&mut s, "REVOKE ALL ON v FROM ru");
    assert_eq!(rows(&mut s, ACL), "a|\nb|\n");
    let _ = child.kill();
    let _ = child.wait();
}
