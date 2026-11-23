//! 9.2.0 — the operator class catalogs as PostgreSQL 18.6 holds them:
//! pg_opfamily had one family per class under the class's oid, every class
//! named itself its family with no input type and no default, and pg_amop
//! and pg_amproc were empty, so psql's `\dAc`, `\dAf` and `\dAo` showed
//! nothing PostgreSQL shows. The classes SPG carries for extensions keep a
//! family of their own.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn operator_classes_and_families_are_postgresqls() {
    let mut e = Engine::new();
    for (sql, want) in [
        (
            "SELECT opcfamily, opcintype, opcdefault FROM pg_opclass WHERE oid = 1978",
            "1976|23|t",
        ),
        (
            "SELECT opfname, opfmethod FROM pg_opfamily WHERE oid = 1976",
            "integer_ops|403",
        ),
        (
            "SELECT (SELECT count(*) FROM pg_opfamily WHERE oid < 20000), \
             (SELECT count(*) FROM pg_amop), (SELECT count(*) FROM pg_amproc)",
            "146|945|714",
        ),
        (
            "SELECT amopstrategy, amopopr::regoperator, amoppurpose FROM pg_amop \
             WHERE amopfamily = 1976 AND amoplefttype = 23 AND amoprighttype = 23 \
             ORDER BY amopstrategy LIMIT 2",
            "1|<(integer,integer)|s\n2|<=(integer,integer)|s",
        ),
        (
            "SELECT amproc FROM pg_amproc WHERE oid = 10000",
            "btarraycmp",
        ),
        // pgvector's classes, which PostgreSQL does not carry, one per method
        (
            "SELECT count(*) FROM pg_opclass c JOIN pg_opfamily f ON f.oid = c.opcfamily \
             WHERE c.opcname = 'vector_l2_ops'",
            "2",
        ),
        (
            "SELECT count(*) FROM pg_opclass c \
             WHERE NOT EXISTS (SELECT 1 FROM pg_opfamily f WHERE f.oid = c.opcfamily)",
            "0",
        ),
        ("SELECT pg_opfamily_is_visible(1976)", "t"),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
