//! 9.2.0 — the `has_*_privilege` functions refuse a role that does not
//! exist, and `has_table_privilege` knows the system relations.
//!
//! `has_type_privilege('nosuchrole', 'int4', 'USAGE')` answered `t`, and
//! `has_table_privilege('pg_class', 'SELECT')` said the relation does not
//! exist. Expected values are PostgreSQL 18.6's.

use crate::common;
use crate::e2e_error_position_900::{at, open, refused, run};
use crate::e2e_table_locks_920::ok;

#[test]
fn privilege_functions_answer_as_postgresql_does() {
    let dir = common::tmp_base().join(format!("spg-e2e-priv-roles-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(&mut s, "CREATE ROLE plainr");
    for sql in [
        "SELECT has_table_privilege('pg_class', 'SELECT')",
        "SELECT has_table_privilege('information_schema.tables', 'SELECT')",
        // a superuser holds every privilege on a system relation
        "SELECT has_table_privilege('pg_class', 'INSERT')",
        "SELECT has_table_privilege('plainr', 'pg_class', 'SELECT')",
    ] {
        assert_eq!(ok(&mut s, sql), ["t"], "{sql}");
    }
    // anyone else only SELECT
    assert_eq!(
        ok(
            &mut s,
            "SELECT has_table_privilege('plainr', 'pg_class', 'INSERT')"
        ),
        ["f"]
    );
    for (sql, code, msg, pos) in [
        (
            "SELECT has_type_privilege('nosuchrole', 'int4', 'USAGE')",
            "42704",
            "role \"nosuchrole\" does not exist",
            None,
        ),
        (
            "SELECT has_table_privilege('nosuchrole', 'pg_class', 'SELECT')",
            "42704",
            "role \"nosuchrole\" does not exist",
            None,
        ),
        (
            "SELECT has_type_privilege('nosuchtype', 'USAGE')",
            "42704",
            "type \"nosuchtype\" does not exist",
            None,
        ),
        (
            "SELECT 'nosuch'::regrole",
            "42704",
            "role \"nosuch\" does not exist",
            Some("'nosuch'"),
        ),
    ] {
        let (got_code, got_msg, got_pos) = refused(&mut s, sql);
        assert_eq!((got_code.as_str(), got_msg.as_str()), (code, msg), "{sql}");
        assert_eq!(got_pos, pos.map(|n| at(sql, n)), "{sql}");
    }
}
