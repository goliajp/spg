//! 9.2.0 — `DROP ROLE` refuses while the role owns something or holds
//! privileges anywhere, and names each one.
//!
//! Only a table's privileges and owner were looked at: a role holding a
//! grant on a sequence, a schema, a function, a type, a view, a column or
//! the database was dropped, and its entries stayed in the lists — for a
//! role created again under the name to inherit. Expected values are
//! PostgreSQL 18.6's for the same statements.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn a_role_that_owns_or_holds_anything_is_not_dropped() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let db = one(&mut s, "SELECT current_database()");
    let me = one(&mut s, "SELECT current_user");
    for sql in [
        "CREATE ROLE dq1",
        // a default made and taken back: made again later, it is numbered then
        "ALTER DEFAULT PRIVILEGES FOR ROLE dq1 GRANT SELECT ON TABLES TO PUBLIC",
        "ALTER DEFAULT PRIVILEGES FOR ROLE dq1 REVOKE SELECT ON TABLES FROM PUBLIC",
        "CREATE TABLE qt (a int)",
        "CREATE SEQUENCE qs",
        "CREATE SCHEMA qn",
        "CREATE FUNCTION qf() RETURNS int LANGUAGE sql AS 'select 1'",
        "CREATE TYPE qe AS ENUM ('a')",
        "CREATE VIEW qv AS SELECT 1 AS a",
        "GRANT USAGE ON SEQUENCE qs TO dq1",
        "GRANT USAGE ON SCHEMA qn TO dq1",
        "GRANT EXECUTE ON FUNCTION qf() TO dq1",
        "GRANT USAGE ON TYPE qe TO dq1",
        "GRANT SELECT ON qv TO dq1",
        "GRANT SELECT (a) ON qt TO dq1",
    ] {
        ok(&mut s, sql);
    }
    ok(&mut s, &format!("GRANT CONNECT ON DATABASE {db} TO dq1"));
    let refused = |s: &mut _| {
        let (e, detail) = err_detail(s, "DROP ROLE dq1");
        assert!(e.starts_with("2BP01"), "{e}");
        detail
    };
    let e = refused(&mut s);
    let held = format!(
        "privileges for database {db}\nprivileges for column a of table qt\nprivileges for sequence qs\n\
         privileges for schema qn\nprivileges for function qf()\nprivileges for type qe\nprivileges for view qv"
    );
    assert_eq!(e, held);
    for sql in [
        "REVOKE ALL ON SEQUENCE qs FROM dq1",
        "REVOKE ALL ON SCHEMA qn FROM dq1",
        "REVOKE ALL ON FUNCTION qf() FROM dq1",
        "REVOKE ALL ON TYPE qe FROM dq1",
        "REVOKE ALL ON qv FROM dq1",
        "REVOKE ALL (a) ON qt FROM dq1",
        "CREATE TABLE qo (a int)",
        "ALTER TABLE qo OWNER TO dq1",
        "CREATE TYPE qe2 AS ENUM ('b')",
        "ALTER TYPE qe2 OWNER TO dq1",
        "CREATE VIEW qv2 AS SELECT 1 AS a",
        "ALTER VIEW qv2 OWNER TO dq1",
        "ALTER SCHEMA qn OWNER TO dq1",
        "ALTER FUNCTION qf() OWNER TO dq1",
        "ALTER SEQUENCE qs OWNER TO dq1",
        "ALTER DEFAULT PRIVILEGES FOR ROLE dq1 GRANT SELECT ON TABLES TO PUBLIC",
        "CREATE SCHEMA qs2",
        "ALTER DEFAULT PRIVILEGES IN SCHEMA qs2 GRANT USAGE ON SEQUENCES TO dq1",
    ] {
        ok(&mut s, sql);
    }
    ok(&mut s, &format!("REVOKE ALL ON DATABASE {db} FROM dq1"));
    // an owner's own entry in a list is not a dependency of its own
    let e = refused(&mut s);
    let owned = format!(
        "owner of sequence qs\nowner of schema qn\nowner of function qf()\nowner of table qo\n\
         owner of type qe2\nowner of view qv2\n\
         owner of default privileges on new relations belonging to role dq1\n\
         privileges for default privileges on new sequences belonging to role {me} in schema qs2"
    );
    assert_eq!(e, owned);
    child.kill().unwrap();
    child.wait().unwrap();
}
