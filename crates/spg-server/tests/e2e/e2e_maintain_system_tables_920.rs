//! 9.2.0 — a database-wide VACUUM or ANALYZE by a role that may maintain no
//! system table warns of each of them, in the order PostgreSQL 18.6's
//! `pg_class` holds them, before the user's tables it may not maintain; a
//! superuser and a `pg_maintain` member are warned of none. Expected
//! values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

/// The warnings a statement draws, in order.
fn warnings(s: &mut std::net::TcpStream, sql: &str) -> Vec<String> {
    let msgs = query(s, sql);
    msgs.iter()
        .filter(|m| m.ty == b'N')
        .filter_map(|m| field(&m.body, b'M'))
        .collect()
}

#[test]
fn a_database_wide_maintenance_warns_of_each_system_table() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create role zz_an",
        "create role zz_m",
        "grant pg_maintain to zz_m",
        "create table ut (a int)",
    ] {
        ok(&mut s, sql);
    }
    assert!(warnings(&mut s, "analyze").is_empty(), "a superuser");
    ok(&mut s, "set role zz_an");
    for verb in ["analyze", "vacuum"] {
        let got = warnings(&mut s, verb);
        let said = |name: &str| format!("permission denied to {verb} \"{name}\", skipping it");
        assert_eq!(got.len(), 69, "{verb}: {got:?}");
        assert_eq!(got[0], said("pg_statistic"));
        assert_eq!(got[1], said("pg_type"));
        assert_eq!(got[67], said("pg_subscription_rel"));
        assert_eq!(got[68], said("ut"));
    }
    ok(&mut s, "reset role");
    ok(&mut s, "set role zz_m");
    assert!(
        warnings(&mut s, "analyze").is_empty(),
        "a pg_maintain member"
    );
}
