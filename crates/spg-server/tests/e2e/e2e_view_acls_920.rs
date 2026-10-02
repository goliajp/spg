//! 9.2.0 — a view has privileges, and what it reads or writes is checked
//! as its owner.
//!
//! A view kept no privileges at all: GRANT on one said it did not exist,
//! a read checked the view's tables as the reader, and a write through it
//! was checked against nothing — a role holding no privilege anywhere
//! could insert, update and delete the rows of any table an updatable view
//! stood over. Expected values are PostgreSQL 18.6's for the same
//! statements.

use std::net::TcpStream;

use crate::e2e_drop_column_920::{across_restarts, err, one, start};
use crate::e2e_table_locks_920::{ok, q, unique_dir};

fn rows(s: &mut TcpStream, sql: &str) -> String {
    q(s, sql).unwrap().join("\n")
}

fn denied(s: &mut TcpStream, sql: &str, what: &str) {
    let e = err(s, sql);
    assert!(
        e.starts_with("42501") && e.ends_with(&format!("permission denied for {what}")),
        "{sql}: {e}"
    );
}

const ACLS: &str =
    "SELECT relname, relacl FROM pg_class WHERE relname IN ('v', 'w', 'iv') ORDER BY 1";

#[test]
fn views_have_privileges_and_read_as_their_owner() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE vo",
        "CREATE ROLE vu",
        "GRANT CREATE ON SCHEMA public TO vo",
        "CREATE TABLE b (a int, s text)",
        "INSERT INTO b VALUES (1, 'x')",
        "GRANT SELECT, INSERT, UPDATE, DELETE ON b TO vo",
        "SET ROLE vo",
        "CREATE VIEW v AS SELECT a FROM b",
        "CREATE VIEW w AS SELECT a FROM v",
        "CREATE VIEW iv WITH (security_invoker) AS SELECT a FROM b",
        "SET ROLE vu",
    ] {
        ok(&mut s, sql);
    }
    // nothing granted on the view: no read, and no write through it
    denied(&mut s, "SELECT * FROM v", "view v");
    denied(&mut s, "INSERT INTO v VALUES (2)", "view v");
    for sql in [
        "SET ROLE vo",
        "GRANT SELECT, INSERT ON v TO vu",
        "GRANT SELECT ON w, iv TO vu",
        "GRANT UPDATE ON v TO vu WITH GRANT OPTION",
        "RESET ROLE",
    ] {
        ok(&mut s, sql);
    }
    let acls =
        "iv|{vo=arwdDxtm/vo,vu=r/vo}\nv|{vo=arwdDxtm/vo,vu=arw*/vo}\nw|{vo=arwdDxtm/vo,vu=r/vo}";
    assert_eq!(rows(&mut s, ACLS), acls);
    let child = across_restarts(&dir, child, |s| {
        assert_eq!(rows(s, ACLS), acls);
        assert_eq!(
            one(s, "SELECT reloptions FROM pg_class WHERE relname = 'iv'"),
            "{security_invoker=true}"
        );
    });
    let mut s = crate::e2e_drop_column_920::reconnect(&dir);
    ok(&mut s, "SET ROLE vu");
    // the view's table is read as the view's owner, nested views included
    for sql in [
        "SELECT * FROM v",
        "SELECT * FROM w",
        "SELECT * FROM (SELECT a FROM v) s",
        "WITH c AS (SELECT a FROM w) SELECT * FROM c",
    ] {
        assert_eq!(one(&mut s, sql), "1", "{sql}");
    }
    // ... unless the view reads as its reader; and a query's own CTE is
    // never taken for a view, whatever it is called
    denied(&mut s, "SELECT * FROM iv", "table b");
    denied(&mut s, "SELECT * FROM b", "table b");
    denied(
        &mut s,
        "WITH v AS (SELECT a FROM b) SELECT * FROM v",
        "table b",
    );
    denied(
        &mut s,
        "WITH __spg_view_v AS (SELECT a FROM b) SELECT * FROM __spg_view_v",
        "table b",
    );
    ok(&mut s, "INSERT INTO v VALUES (2)");
    ok(&mut s, "UPDATE v SET a = 3 WHERE a = 2");
    denied(&mut s, "DELETE FROM v", "view v");
    assert_eq!(
        one(
            &mut s,
            "SELECT has_table_privilege('v', 'INSERT')::text || has_table_privilege('v', 'DELETE')::text"
        ),
        "truefalse"
    );
    // a view takes its creator's default privileges; reading a column in a
    // WHERE needs SELECT on the view even to update it
    for sql in [
        "SET ROLE vo",
        "ALTER DEFAULT PRIVILEGES GRANT SELECT ON TABLES TO vu",
        "CREATE VIEW dv AS SELECT a FROM b",
        "REVOKE SELECT ON v FROM vu",
        "SET ROLE vu",
    ] {
        ok(&mut s, sql);
    }
    denied(&mut s, "UPDATE v SET a = a WHERE a = 1", "view v");
    ok(&mut s, "UPDATE v SET a = 5");
    for sql in ["SET ROLE vo", "GRANT SELECT ON v TO vu", "RESET ROLE"] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(&mut s, "SELECT relacl FROM pg_class WHERE relname = 'dv'"),
        "{vo=arwdDxtm/vo,vu=r/vo}"
    );
    assert_eq!(
        rows(
            &mut s,
            "SELECT table_name, privilege_type, is_grantable FROM information_schema.role_table_grants \
             WHERE grantee = 'vu' ORDER BY 1, 2"
        ),
        "dv|SELECT|NO\niv|SELECT|NO\nv|INSERT|NO\nv|SELECT|NO\nv|UPDATE|YES\nw|SELECT|NO"
    );
    // the owner losing the table loses it for every reader, a superuser too
    // a SECURITY DEFINER body reads a view as its owner, tables beside it too
    ok(&mut s, "SET ROLE vo");
    ok(
        &mut s,
        "CREATE FUNCTION fv() RETURNS bigint LANGUAGE sql SECURITY DEFINER \
         AS 'SELECT count(*) FROM v JOIN b USING (a)'",
    );
    ok(&mut s, "SET ROLE vu");
    assert_eq!(one(&mut s, "SELECT fv()"), "4");
    denied(&mut s, "SELECT count(*) FROM v JOIN b USING (a)", "table b");
    ok(&mut s, "RESET ROLE");
    // an option committed beside a transaction survives that transaction
    let mut other = crate::e2e_drop_column_920::reconnect(&dir);
    ok(&mut s, "BEGIN");
    ok(&mut s, "CREATE TABLE zz (x int)");
    ok(&mut other, "ALTER VIEW iv SET (security_barrier = true)");
    ok(&mut s, "COMMIT");
    assert_eq!(
        one(
            &mut s,
            "SELECT reloptions FROM pg_class WHERE relname = 'iv'"
        ),
        "{security_invoker=true,security_barrier=true}"
    );
    ok(&mut s, "REVOKE SELECT, INSERT ON b FROM vo");
    ok(&mut s, "SET ROLE vu");
    for sql in [
        "SELECT * FROM v",
        "SELECT * FROM w",
        "INSERT INTO v VALUES (4)",
    ] {
        denied(&mut s, sql, "table b");
    }
    ok(&mut s, "RESET ROLE");
    denied(&mut s, "SELECT * FROM v", "table b");
    // the list follows a new owner
    ok(&mut s, "ALTER VIEW v OWNER TO vu");
    assert_eq!(
        one(&mut s, "SELECT relacl FROM pg_class WHERE relname = 'v'"),
        "{vu=arw*dDxtm/vu}"
    );
    ok(&mut s, "ALTER VIEW iv SET (security_invoker = false)");
    assert_eq!(
        one(
            &mut s,
            "SELECT reloptions FROM pg_class WHERE relname = 'iv'"
        ),
        "{security_barrier=true,security_invoker=false}"
    );
    for (sql, code) in [
        (
            "CREATE VIEW bad WITH (security_invoker = maybe) AS SELECT 1 AS a",
            "22023",
        ),
        ("CREATE VIEW bad WITH (nosuch) AS SELECT 1 AS a", "22023"),
        (
            "CREATE VIEW bad WITH (check_option = local) AS SELECT 1 AS a",
            "0A000",
        ),
    ] {
        let e = err(&mut s, sql);
        assert!(e.starts_with(code), "{sql}: {e}");
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT count(*) FROM pg_class WHERE relname = 'bad'"
        ),
        "0"
    );
    assert_eq!(rows(&mut s, "SELECT * FROM b ORDER BY a"), "5|x\n5|NULL");
    let mut child = child;
    child.kill().unwrap();
    child.wait().unwrap();
}
