//! 9.2.0 — a role that is not a superuser reads the system catalogs.
//!
//! Every catalog relation was refused to it (`permission denied for table
//! __spg_pg_class`), so a tool or ORM connected as an ordinary role could
//! not introspect anything. PostgreSQL grants SELECT on the catalogs to
//! PUBLIC and revokes it on the few that hold secrets or server files;
//! that list is PostgreSQL 18.6's, read with `has_table_privilege` for a
//! role made for the purpose.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, q, unique_dir};

/// PostgreSQL 18.6's catalog relations PUBLIC may not read, and what a
/// read of each is refused as.
const NOT_PUBLIC: &[(&str, &str)] = &[
    ("information_schema._pg_foreign_data_wrappers", "view"),
    ("information_schema._pg_foreign_servers", "view"),
    ("information_schema._pg_foreign_table_columns", "view"),
    ("information_schema._pg_foreign_tables", "view"),
    ("information_schema._pg_user_mappings", "view"),
    ("information_schema.sql_parts", "table"),
    ("information_schema.transforms", "view"),
    ("pg_catalog.pg_aios", "view"),
    ("pg_catalog.pg_authid", "table"),
    ("pg_catalog.pg_backend_memory_contexts", "view"),
    ("pg_catalog.pg_config", "view"),
    ("pg_catalog.pg_file_settings", "view"),
    ("pg_catalog.pg_hba_file_rules", "view"),
    ("pg_catalog.pg_ident_file_mappings", "view"),
    ("pg_catalog.pg_largeobject", "table"),
    ("pg_catalog.pg_replication_origin_status", "view"),
    ("pg_catalog.pg_shadow", "view"),
    ("pg_catalog.pg_shmem_allocations", "view"),
    ("pg_catalog.pg_shmem_allocations_numa", "view"),
    ("pg_catalog.pg_statistic", "table"),
    ("pg_catalog.pg_statistic_ext_data", "table"),
    ("pg_catalog.pg_subscription", "table"),
    ("pg_catalog.pg_user_mapping", "table"),
];

#[test]
fn a_plain_role_reads_what_public_may_read() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let mut rels = ok(
        &mut s,
        "SELECT n.nspname || '.' || c.relname FROM pg_class c \
         JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE n.nspname IN ('pg_catalog', 'information_schema') \
         AND c.relkind IN ('r', 'v', 'm') ORDER BY 1",
    );
    assert!(rels.len() > 100, "{} catalog relations", rels.len());
    // the refused ones too, whether or not pg_class lists them
    for (r, _) in NOT_PUBLIC {
        if !rels.iter().any(|x| x == r) {
            rels.push(String::from(*r));
        }
    }
    rels.sort();
    // only what a superuser can read is a question about privilege
    let readable: Vec<&String> = rels
        .iter()
        .filter(|r| q(&mut s, &format!("SELECT * FROM {r} LIMIT 0")).is_ok())
        .collect();
    ok(&mut s, "CREATE ROLE n9");
    ok(&mut s, "SET ROLE n9");
    let mut refused = Vec::new();
    for r in &readable {
        if let Err(e) = q(&mut s, &format!("SELECT * FROM {r} LIMIT 0")) {
            refused.push(format!("{r}: {e}"));
        }
    }
    let want: Vec<String> = NOT_PUBLIC
        .iter()
        .filter(|(r, _)| readable.iter().any(|x| x == r))
        .map(|(r, kind)| {
            let bare = r.rsplit('.').next().unwrap();
            format!("{r}: 42501 permission denied for {kind} {bare}")
        })
        .collect();
    assert_eq!(refused, want);
    // granted column by column: everything but the connection string
    for (sql, refused) in [
        ("SELECT subname, subenabled FROM pg_subscription", false),
        ("SELECT subconninfo FROM pg_subscription", true),
    ] {
        assert_eq!(q(&mut s, sql).is_err(), refused, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
