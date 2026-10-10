//! 9.2.0 — what `'…'::regtype` and `to_regtype` accept.
//!
//! A quoted name (`'"int4"'`, `'"char"'`) and a name with a type modifier
//! (`'numeric(10,2)'`) were "type does not exist", the error quoted the
//! quotes, and `to_regtype` kept a list of its own that knew neither.
//! Expected values are PostgreSQL 18.6's.

use crate::common;
use crate::e2e_error_position_900::{open, refused, run};
use crate::e2e_table_locks_920::ok;

#[test]
fn regtype_reads_quoted_names_and_modifiers() {
    let dir = common::tmp_base().join(format!("spg-e2e-regtype-in-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(&mut s, "CREATE TYPE tmood AS ENUM ('a')");
    for (sql, want) in [
        (
            "SELECT 'numeric(10,2)'::regtype, 'varchar(5)'::regtype, \
             'timestamp(3) with time zone'::regtype, 'bit(4)'::regtype, 'int4 []'::regtype",
            "numeric|character varying|timestamp with time zone|bit|integer[]",
        ),
        ("SELECT 'numeric(10,2)[]'::regtype", "numeric[]"),
        (
            "SELECT '\"int4\"'::regtype, 'pg_catalog.\"int4\"'::regtype, 'pg_catalog.int4'::regtype",
            "integer|integer|integer",
        ),
        (
            "SELECT '\"char\"'::regtype, '\"char\"'::regtype::oid, 'char'::regtype, '\"char\"[]'::regtype",
            "\"char\"|18|character|\"char\"[]",
        ),
        (
            "SELECT to_regtype('int4'), to_regtype('\"int4\"'), to_regtype('nosuch') IS NULL, \
             to_regtype('\"Int4\"') IS NULL",
            "integer|integer|t|t",
        ),
        (
            "SELECT to_regtype('\"char\"'), to_regtype('numeric(10,2)'), to_regtype('tmood[]'), \
             to_regtype('nosch.tmood') IS NULL",
            "\"char\"|numeric|tmood[]|t",
        ),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
    for (sql, msg) in [
        ("SELECT '\"Int4\"'::regtype", "type \"Int4\" does not exist"),
        (
            "SELECT '\"double precision\"'::regtype",
            "type \"double precision\" does not exist",
        ),
    ] {
        let (code, got, _) = refused(&mut s, sql);
        assert_eq!((code.as_str(), got.as_str()), ("42704", msg), "{sql}");
    }
}
