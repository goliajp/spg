//! 9.2.0 — the catalog's own relations carry PostgreSQL's ACLs.
//!
//! Every `pg_catalog` and `information_schema` table and view had a NULL
//! `relacl`, so `aclexplode(relacl)` over `pg_class` found nothing to
//! explode. PostgreSQL 18.6 gives the bootstrap superuser everything and
//! PUBLIC read, except the catalogs that hold secrets or server state.

use crate::common;
use crate::e2e_error_position_900::open;
use crate::e2e_table_locks_920::ok;

#[test]
fn catalog_relations_carry_pg_acls() {
    let dir = common::tmp_base().join(format!("spg-e2e-catalog-acls-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    let acl = |rel: &str| {
        format!(
            "SELECT replace(relacl::text, (SELECT rolname FROM pg_roles WHERE oid = 10), 'O') \
             FROM pg_class WHERE relname = '{rel}'"
        )
    };
    for (rel, want) in [
        ("pg_class", "{O=arwdDxtm/O,=r/O}"),
        ("pg_roles", "{O=arwdDxtm/O,=r/O}"),
        ("pg_authid", "{O=arwdDxtm/O}"),
        ("pg_statistic", "{O=arwdDxtm/O}"),
        ("pg_settings", "{O=arwdDxtm/O,=rw/O}"),
        ("tables", "{O=arwdDxtm/O,=r/O}"),
        ("_pg_foreign_servers", "NULL"),
    ] {
        assert_eq!(ok(&mut s, &acl(rel)), [want], "{rel}");
    }
    assert_eq!(
        ok(
            &mut s,
            "SELECT count(*) FROM pg_class c, aclexplode(c.relacl) a WHERE c.relname = 'pg_class'"
        ),
        ["9"]
    );
}
