//! Two correlated scalar subqueries in one expression, each `inner.oid =
//! outer.objid`, from pg_depend into pg_attrdef / pg_constraint / pg_class /
//! pg_rewrite. A `coalesce` of them answered NULL on some rows where
//! PostgreSQL 18.6 finds the object; casting both sides to int8 hid it.
//!
//! The per-row path clones the host expression and found a subquery's
//! batched key map by the address of the subquery in that clone. Two
//! subqueries of one row are freed together, and on the next row the
//! allocator can hand each the other's address, so the pg_constraint lookup
//! read pg_attrdef's map and missed. Expected rows are PostgreSQL 18.6's.

use spg_engine::{Engine, QueryResult};

fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    let QueryResult::Rows { rows, .. } = e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"))
    else {
        panic!("expected rows for {sql}");
    };
    rows.into_iter()
        .map(|r| spg_engine::eval::value_to_text(r.values.first().expect("one column")))
        .collect()
}

fn fixture() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE FUNCTION h(int) RETURNS int LANGUAGE sql IMMUTABLE RETURN 1",
        "CREATE DOMAIN dq AS int CHECK (h(value) > 0)",
        "CREATE TABLE q2 (a int DEFAULT h(1) CHECK (h(a) > 0), \
         b int DEFAULT h(2) CHECK (h(b) > 0), c int DEFAULT h(3) CHECK (h(c) > 0), \
         e int DEFAULT h(4) CHECK (h(e) > 0))",
        "CREATE VIEW v AS SELECT a FROM q2",
    ] {
        e.execute(sql)
            .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
    }
    e
}

const DEFAULT: &str = "(SELECT 'default ' || a.attname FROM pg_attrdef ad \
     JOIN pg_attribute a ON a.attrelid = ad.adrelid AND a.attnum = ad.adnum \
     WHERE ad.oid = d.objid)";
const CONSTRAINT: &str =
    "(SELECT 'constraint ' || conname FROM pg_constraint c WHERE c.oid = d.objid)";
const ON_H: &str = "FROM pg_depend d WHERE d.refobjid = 'h(int)'::regprocedure ORDER BY 1";

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(ToString::to_string).collect()
}

fn objects_on_h() -> Vec<String> {
    s(&[
        "constraint dq_check",
        "constraint q2_a_check",
        "constraint q2_b_check",
        "constraint q2_c_check",
        "constraint q2_e_check",
        "default a",
        "default b",
        "default c",
        "default e",
    ])
}

#[test]
fn coalesce_of_two_correlated_catalog_lookups_finds_every_object() {
    let mut e = fixture();
    let sql = format!("SELECT coalesce({DEFAULT}, {CONSTRAINT}) {ON_H}");
    assert_eq!(rows(&mut e, &sql), objects_on_h(), "{sql}");
    let sql = format!("SELECT coalesce({CONSTRAINT}, {DEFAULT}) {ON_H}");
    assert_eq!(rows(&mut e, &sql), objects_on_h(), "{sql}");
}

#[test]
fn a_lookup_that_misses_stays_null_beside_one_that_hits() {
    let mut e = fixture();
    let sql = format!(
        "SELECT coalesce((SELECT 'relation ' || relname FROM pg_class c WHERE c.oid = d.objid), \
         {CONSTRAINT}, '-') {ON_H}"
    );
    let mut want = s(&["-", "-", "-", "-"]);
    want.extend(objects_on_h().into_iter().take(5));
    assert_eq!(rows(&mut e, &sql), want, "{sql}");
}

#[test]
fn three_correlated_lookups_into_constraint_rewrite_and_type() {
    let mut e = fixture();
    let sql = format!(
        "SELECT coalesce({CONSTRAINT}, \
         (SELECT 'rule on ' || c.relname FROM pg_rewrite r JOIN pg_class c ON c.oid = r.ev_class \
          WHERE r.oid = d.objid), \
         (SELECT 'type ' || typname FROM pg_type t WHERE t.oid = d.objid)) \
         FROM pg_depend d WHERE d.refobjid = 'q2'::regclass AND d.classid IN \
         ('pg_constraint'::regclass, 'pg_rewrite'::regclass, 'pg_type'::regclass) ORDER BY 1"
    );
    let want = s(&[
        "constraint q2_a_check",
        "constraint q2_a_check",
        "constraint q2_b_check",
        "constraint q2_b_check",
        "constraint q2_c_check",
        "constraint q2_c_check",
        "constraint q2_e_check",
        "constraint q2_e_check",
        "rule on v",
        "type q2",
    ]);
    assert_eq!(rows(&mut e, &sql), want, "{sql}");
}

#[test]
fn two_lookups_joined_by_an_operator() {
    let mut e = fixture();
    let sql = format!(
        "SELECT {CONSTRAINT} || '/' || \
         (SELECT 'relation ' || relname FROM pg_class c WHERE c.oid = d.refobjid) \
         FROM pg_depend d WHERE d.classid = 'pg_constraint'::regclass \
         AND d.refobjid = 'q2'::regclass ORDER BY 1"
    );
    let mut want = Vec::new();
    for c in ["a", "b", "c", "e"] {
        for _ in 0..2 {
            want.push(format!("constraint q2_{c}_check/relation q2"));
        }
    }
    assert_eq!(rows(&mut e, &sql), want, "{sql}");
}

#[test]
fn oid_columns_compare_in_exists_in_and_join() {
    let mut e = fixture();
    let names = s(&[
        "dq_check",
        "q2_a_check",
        "q2_b_check",
        "q2_c_check",
        "q2_e_check",
    ]);
    for sql in [
        "SELECT c.conname FROM pg_constraint c WHERE EXISTS (SELECT 1 FROM pg_depend d \
         WHERE d.objid = c.oid AND d.refobjid = 'h(int)'::regprocedure) ORDER BY 1",
        "SELECT c.conname FROM pg_constraint c WHERE c.oid IN (SELECT d.objid FROM pg_depend d \
         WHERE d.refobjid = 'h(int)'::regprocedure) ORDER BY 1",
        "SELECT c.conname FROM pg_depend d JOIN pg_constraint c ON c.oid = d.objid \
         WHERE d.refobjid = 'h(int)'::regprocedure ORDER BY 1",
    ] {
        assert_eq!(rows(&mut e, sql), names, "{sql}");
    }
}

#[test]
fn oid_against_regproc_columns_and_literals() {
    let mut e = fixture();
    let sql = "SELECT (SELECT proname FROM pg_proc p WHERE p.oid = t.typinput) || ' ' || \
               (SELECT proname FROM pg_proc p WHERE p.oid = t.typoutput) \
               FROM pg_type t WHERE t.typname IN ('int4', 'text') ORDER BY 1";
    assert_eq!(rows(&mut e, sql), s(&["int4in int4out", "textin textout"]));
    let sql = "SELECT coalesce((SELECT relname FROM pg_class c WHERE c.oid = d.refobjid \
               AND c.relkind = 'v'), (SELECT relname FROM pg_class c WHERE c.oid = d.refobjid \
               AND c.relkind = 'r')) FROM pg_depend d WHERE d.classid = 'pg_rewrite'::regclass \
               AND d.refobjid IN ('q2'::regclass, 'v'::regclass) AND d.deptype = 'n' ORDER BY 1";
    assert_eq!(rows(&mut e, sql), s(&["q2"]));
    let sql = "SELECT count(*) FROM pg_class WHERE oid = 1259";
    assert_eq!(rows(&mut e, sql), s(&["1"]));
    let sql = "SELECT (SELECT relname FROM pg_class c WHERE c.oid = x.o) \
               FROM (VALUES (1259::oid), (1255::oid)) x(o) ORDER BY 1";
    assert_eq!(rows(&mut e, sql), s(&["pg_class", "pg_proc"]));
}
