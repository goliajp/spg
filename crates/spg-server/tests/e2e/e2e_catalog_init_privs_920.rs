//! 9.2.0 — `pg_init_privs` lists the ACL each `pg_catalog` relation starts
//! with, so pg_dump, which writes a GRANT for every ACL that differs from
//! its initial one, writes none for the catalog's own tables. With only
//! the two schemas listed, the dump of an empty database granted SELECT on
//! 131 catalog relations. Expected values are PostgreSQL 18.6's.

use crate::e2e_copy_903::rows;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn the_catalog_relations_start_with_their_acls() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in [
        (
            "SELECT count(*) FROM pg_class c LEFT JOIN pg_init_privs p ON p.objoid = c.oid AND p.classoid = 'pg_class'::regclass AND p.objsubid = 0 WHERE c.relnamespace = 'pg_catalog'::regnamespace AND c.relacl IS DISTINCT FROM p.initprivs",
            "0\n",
        ),
        (
            "SELECT objoid::regclass, privtype, initprivs FROM pg_init_privs WHERE classoid = 'pg_class'::regclass AND objoid IN ('pg_authid'::regclass, 'pg_class'::regclass, 'pg_settings'::regclass, 'pg_aios'::regclass) ORDER BY 1",
            "pg_class|i|{postgres=arwdDxtm/postgres,=r/postgres}\npg_authid|i|{postgres=arwdDxtm/postgres}\npg_settings|i|{postgres=arwdDxtm/postgres,=rw/postgres}\npg_aios|i|{postgres=arwdDxtm/postgres,pg_read_all_stats=r/postgres}\n",
        ),
        (
            "SELECT count(*) FROM pg_init_privs WHERE classoid = 'pg_class'::regclass AND objoid = 'information_schema.tables'::regclass",
            "0\n",
        ),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
