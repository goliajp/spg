//! 9.2.0 — `CREATE ACCESS METHOD` and `DROP ACCESS METHOD`, and `DROP
//! TABLESPACE IF EXISTS`, answer as PostgreSQL 18.6 does for the objects
//! SPG has: a built-in access method already exists and cannot be
//! dropped, a missing one does not exist (42704) or, under IF EXISTS, is
//! skipped with a NOTICE. Making a new access method is accepted with a
//! WARNING, so a dump restores, as SPG does for tablespaces. SPG used to
//! answer every one of these with success.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn access_methods_answer_as_pg_does() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, code, message) in [
        (
            "DROP ACCESS METHOD btree",
            "2BP01",
            "cannot drop access method btree because it is required by the database system",
        ),
        (
            "DROP ACCESS METHOD nosuch",
            "42704",
            "access method \"nosuch\" does not exist",
        ),
        (
            "CREATE ACCESS METHOD btree TYPE INDEX HANDLER bthandler",
            "42710",
            "access method \"btree\" already exists",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some(code), "{sql}");
        assert_eq!(field(&e.body, b'M').as_deref(), Some(message), "{sql}");
    }
    for (sql, severity, message) in [
        (
            "DROP ACCESS METHOD IF EXISTS nosuch",
            "NOTICE",
            "access method \"nosuch\" does not exist, skipping",
        ),
        (
            "DROP TABLESPACE IF EXISTS nosuch",
            "NOTICE",
            "tablespace \"nosuch\" does not exist, skipping",
        ),
        (
            "CREATE ACCESS METHOD myam TYPE INDEX HANDLER bthandler",
            "WARNING",
            "access methods are not provided by this build; SPG accepts the statement so a dump restores, but the access method does not exist",
        ),
    ] {
        let msgs = query(&mut s, sql);
        assert!(msgs.iter().all(|m| m.ty != b'E'), "{sql}");
        let n = msgs.iter().find(|m| m.ty == b'N').expect(sql);
        assert_eq!(field(&n.body, b'V').as_deref(), Some(severity), "{sql}");
        assert_eq!(field(&n.body, b'M').as_deref(), Some(message), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
