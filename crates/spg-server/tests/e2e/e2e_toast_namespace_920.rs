//! 9.2.0 — `pg_toast` is a schema, and every namespace reads back as its
//! own name.
//!
//! `pg_namespace` had no `pg_toast` row, so `99::regnamespace` printed
//! `99`, `'pg_toast'::regnamespace` and `has_schema_privilege('pg_toast',
//! …)` said the schema does not exist, and SPG's own `pg_spg` read back
//! as `13500`. Expected values are PostgreSQL 18.6's.

use crate::common;
use crate::e2e_error_position_900::{open, run};
use crate::e2e_table_locks_920::ok;

#[test]
fn pg_toast_is_a_schema() {
    let dir = common::tmp_base().join(format!("spg-e2e-toast-ns-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(&mut s, "CREATE ROLE plaint");
    for (sql, want) in [
        (
            "SELECT 11::regnamespace, 2200::regnamespace, 99::regnamespace",
            "pg_catalog|public|pg_toast",
        ),
        (
            "SELECT 'pg_toast'::regnamespace::oid, 'PG_TOAST'::regnamespace",
            "99|pg_toast",
        ),
        (
            "SELECT oid, nspname, nspowner, nspacl IS NULL FROM pg_namespace WHERE oid = 99",
            "99|pg_toast|10|t",
        ),
        ("SELECT has_schema_privilege('pg_toast', 'CREATE')", "t"),
        (
            "SELECT has_schema_privilege('plaint', 'pg_toast', 'USAGE')",
            "f",
        ),
        // every namespace's oid reads back as its name, and its name as it
        (
            "SELECT bool_and(n.oid::regnamespace::text = quote_ident(n.nspname) \
             AND quote_ident(n.nspname)::regnamespace::oid = n.oid) FROM pg_namespace n",
            "t",
        ),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
}
