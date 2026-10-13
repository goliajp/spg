//! 9.2.0 — `CREATE TABLESPACE` no longer reports a success it does not
//! have. A relative location is refused as PostgreSQL 18.6 refuses it
//! (42P17); otherwise SPG, which keeps one data directory, accepts the
//! statement so a dump restores and says in a WARNING that the
//! tablespace will not exist, as it does for foreign-data objects.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn create_tablespace_says_what_it_does() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let msgs = query(&mut s, "CREATE TABLESPACE ts2 LOCATION 'relative/dir'");
    let e = msgs.iter().find(|m| m.ty == b'E').expect("refused");
    assert_eq!(field(&e.body, b'C').as_deref(), Some("42P17"));
    assert_eq!(
        field(&e.body, b'M').as_deref(),
        Some("tablespace location must be an absolute path")
    );
    let msgs = query(&mut s, "CREATE TABLESPACE ts3 LOCATION '/data/ts3'");
    assert!(msgs.iter().all(|m| m.ty != b'E'), "accepted");
    let n = msgs.iter().find(|m| m.ty == b'N').expect("warned");
    assert_eq!(field(&n.body, b'V').as_deref(), Some("WARNING"));
    child.kill().unwrap();
    child.wait().unwrap();
}
