//! 9.2.0 — a system catalog's whole-row value holds the catalog's own
//! columns, as on PostgreSQL 18.6, not the system columns (ctid, xmin, …)
//! SPG serves beside them. Expected values are PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_catalog_row_holds_its_own_columns() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "select (s.*)::text from pg_am s where amname = 'btree'",
                "(403,btree,bthandler,i)",
            ),
            (
                "select (s)::text from pg_am s where amname = 'hash'",
                "(405,hash,hashhandler,i)",
            ),
            (
                "select to_jsonb(r) - 'oid' from pg_roles r where rolname = 'pg_monitor'",
                "{\"rolname\": \"pg_monitor\", \"rolsuper\": false, \"rolconfig\": null, \"rolinherit\": true, \"rolcanlogin\": false, \"rolcreatedb\": false, \"rolpassword\": \"********\", \"rolbypassrls\": false, \"rolconnlimit\": -1, \"rolcreaterole\": false, \"rolvaliduntil\": null, \"rolreplication\": false}",
            ),
            (
                "select row_to_json(n)::jsonb ? 'ctid', row_to_json(n)::jsonb ? 'nspname' from pg_namespace n where nspname = 'public'",
                "f|t",
            ),
            (
                "select count(*) from jsonb_object_keys((select to_jsonb(c) from pg_class c where relname = 'pg_am'))",
                "34",
            ),
        ],
    );
}
