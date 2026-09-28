//! 9.2.0 — the privilege functions answer about the object an OID names,
//! and find a schema-qualified relation.
//!
//! `has_table_privilege`, `has_function_privilege` and
//! `has_schema_privilege` answered `true` for any OID, one that named
//! nothing included, and a schema-qualified table name (`'hs.ht'`, or
//! `'hs.ht'::regclass`) was "relation does not exist". Answers measured
//! on PostgreSQL 18.6.

use crate::e2e_engine_handles_920::{cells, root, write};
use spg_engine::Engine;

fn err(e: &mut Engine, sql: &str) -> String {
    let x = e.enter_write().execute(sql).expect_err(sql);
    let (code, msg) = spg_engine::sqlstate::error_to_wire(&x);
    format!("{code} {msg}")
}

fn setup() -> Engine {
    let r = root();
    let mut a = r.connect();
    for sql in [
        "CREATE SCHEMA hs",
        "CREATE TABLE hs.ht (x int)",
        "CREATE FUNCTION hs.hf() RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "REVOKE EXECUTE ON FUNCTION hs.hf() FROM PUBLIC",
        "CREATE ROLE hr",
    ] {
        write(&mut a, sql);
    }
    a
}

#[test]
fn an_oid_is_asked_about_what_it_names() {
    let mut a = setup();
    assert_eq!(
        cells(
            &mut a,
            "SELECT has_table_privilege('hr', 'hs.ht'::regclass::oid, 'SELECT'), \
             has_function_privilege('hr', 'hs.hf()'::regprocedure::oid, 'EXECUTE'), \
             has_schema_privilege('hr', (SELECT oid FROM pg_namespace WHERE nspname = 'hs'), 'USAGE')"
        ),
        "false:false:false"
    );
    // An OID that names nothing answers NULL.
    assert_eq!(
        cells(
            &mut a,
            "SELECT has_table_privilege('hr', 999999::oid, 'SELECT') IS NULL, \
             has_function_privilege('hr', 999999::oid, 'EXECUTE') IS NULL, \
             has_schema_privilege('hr', 999999::oid, 'USAGE') IS NULL"
        ),
        "true:true:true"
    );
}

#[test]
fn a_schema_qualified_relation_is_found() {
    let mut a = setup();
    assert_eq!(
        cells(
            &mut a,
            "SELECT has_table_privilege('hr', 'hs.ht', 'SELECT'), \
             has_table_privilege('hr', 'hs.ht'::regclass, 'SELECT')"
        ),
        "false:false"
    );
    assert_eq!(
        err(
            &mut a,
            "SELECT has_sequence_privilege('hr', 'hs.ht', 'USAGE')"
        ),
        "42809 \"hs.ht\" is not a sequence"
    );
}
