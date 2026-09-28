//! 9.2.0 — an object keeps the OID it was given.
//!
//! OIDs were computed from each object's position among the others, so
//! dropping one, or creating one whose name sorts first, moved every one
//! after it — and every reference to it (`atttypid`, `pg_description`,
//! information_schema's `specific_name`) with it; a client that caches
//! OIDs read one object as another. PostgreSQL 18.6 never changes an OID
//! once given.

use crate::e2e_engine_handles_920::{cells, root, write, write_in};
use spg_engine::Engine;

fn oids(e: &mut Engine) -> String {
    cells(
        e,
        "SELECT string_agg(typname || '=' || oid, ' ' ORDER BY typname) FROM pg_type \
         WHERE typname IN ('ea', 'eb', 'mm', 'cz', 'dz', 'aa', 't1', 't2')",
    )
}

#[test]
fn a_type_keeps_its_oid_whatever_happens_around_it() {
    let r = root();
    let mut a = r.connect();
    for sql in [
        "CREATE TYPE ea AS ENUM ('x')",
        "CREATE TYPE eb AS ENUM ('z')",
        "CREATE TYPE cz AS (q int)",
        "CREATE DOMAIN dz AS int",
        "CREATE TABLE tt (e eb)",
    ] {
        write(&mut a, sql);
    }
    let eb = cells(&mut a, "SELECT oid FROM pg_type WHERE typname = 'eb'");
    let cz = cells(
        &mut a,
        "SELECT oid || '/' || typrelid FROM pg_type WHERE typname = 'cz'",
    );
    let dz = cells(&mut a, "SELECT oid FROM pg_type WHERE typname = 'dz'");
    for sql in [
        "DROP TYPE ea",
        "CREATE TYPE aa AS ENUM ('a')",
        "ALTER TYPE eb RENAME TO mm",
        "ALTER DOMAIN dz ADD CONSTRAINT c CHECK (VALUE > 0)",
    ] {
        write(&mut a, sql);
    }
    assert_eq!(
        cells(&mut a, "SELECT oid FROM pg_type WHERE typname = 'mm'"),
        eb
    );
    assert_eq!(
        cells(
            &mut a,
            "SELECT atttypid FROM pg_attribute WHERE attrelid = 'tt'::regclass AND attname = 'e'"
        ),
        eb
    );
    assert_eq!(
        cells(
            &mut a,
            "SELECT oid || '/' || typrelid FROM pg_type WHERE typname = 'cz'"
        ),
        cz
    );
    assert_eq!(
        cells(&mut a, "SELECT oid FROM pg_type WHERE typname = 'dz'"),
        dz
    );
    // Through a snapshot and back.
    let before = oids(&mut a);
    let catalog =
        spg_storage::Catalog::deserialize(&a.enter_read().snapshot()).expect("snapshot loads");
    let mut b = Engine::restore(catalog);
    assert_eq!(oids(&mut b), before);
}

#[test]
fn an_oid_names_its_type() {
    let r = root();
    let mut a = r.connect();
    write(&mut a, "CREATE TYPE eb AS ENUM ('z')");
    let oid = cells(&mut a, "SELECT oid FROM pg_type WHERE typname = 'eb'");
    assert_eq!(cells(&mut a, &format!("SELECT {oid}::regtype")), "eb");
    assert_eq!(cells(&mut a, "SELECT to_regtype('eb')::oid"), oid);
    // Once a type is gone its number names nothing (PG 18.6 renders it as
    // the number).
    write(&mut a, "CREATE TYPE cz AS (q int)");
    write(&mut a, "CREATE DOMAIN dz AS int");
    let gone = cells(
        &mut a,
        "SELECT string_agg(oid::text, ' ' ORDER BY typname) || ' ' || \
         (SELECT typrelid FROM pg_type WHERE typname = 'cz') FROM pg_type \
         WHERE typname IN ('cz', 'dz', 'eb')",
    );
    for sql in ["DROP TYPE eb", "DROP TYPE cz", "DROP DOMAIN dz"] {
        write(&mut a, sql);
    }
    let n: Vec<&str> = gone.split(' ').collect();
    let rendered = cells(
        &mut a,
        &format!(
            "SELECT {}::regtype || ' ' || {}::regtype || ' ' || {}::regtype || ' ' || {}::regclass",
            n[0], n[1], n[2], n[3]
        ),
    );
    assert_eq!(rendered, gone);
}

#[test]
fn two_transactions_creating_types_get_two_oids() {
    let r = root();
    let mut a = r.connect();
    let mut b = r.connect();
    let ta = a.alloc_tx_id();
    let tb = b.alloc_tx_id();
    write_in(&mut a, ta, "BEGIN").unwrap();
    write_in(&mut b, tb, "BEGIN").unwrap();
    write_in(&mut a, ta, "CREATE TYPE t1 AS ENUM ('1')").unwrap();
    write_in(&mut b, tb, "CREATE TYPE t2 AS ENUM ('2')").unwrap();
    write_in(&mut b, tb, "COMMIT").unwrap();
    write_in(&mut a, ta, "COMMIT").unwrap();
    let got = cells(
        &mut a,
        "SELECT count(DISTINCT oid) FROM pg_type WHERE typname IN ('t1', 't2')",
    );
    assert_eq!(got, "2");
    // In commit order, as recovery replaying the two commits would number them.
    assert_eq!(
        cells(
            &mut a,
            "SELECT (SELECT oid FROM pg_type WHERE typname = 't2') < \
                    (SELECT oid FROM pg_type WHERE typname = 't1')"
        ),
        "true"
    );
}

#[test]
fn a_composite_types_relation_row_answers_to_its_oid() {
    let r = root();
    let mut a = r.connect();
    write(&mut a, "CREATE TYPE cz AS (q int)");
    assert_eq!(
        cells(
            &mut a,
            "SELECT typrelid::regclass || ' ' || ('cz'::regclass::oid = typrelid) \
             FROM pg_type WHERE typname = 'cz'"
        ),
        "cz true"
    );
}

fn fm_everywhere(e: &mut Engine, name: &str) -> String {
    cells(
        e,
        &format!(
            "SELECT p.oid || ' ' || '{name}'::regproc::oid || ' ' || \
             (SELECT objoid FROM pg_description WHERE classoid = 1255) || ' ' || \
             (SELECT DISTINCT specific_name FROM information_schema.parameters \
              WHERE specific_name LIKE '{name}\\_%') \
             FROM pg_proc p WHERE p.proname = '{name}'"
        ),
    )
}

#[test]
fn a_function_keeps_its_oid_whatever_happens_around_it() {
    let r = root();
    let mut a = r.connect();
    for sql in [
        "CREATE FUNCTION fm(x int) RETURNS int LANGUAGE sql AS 'SELECT x'",
        "COMMENT ON FUNCTION fm(int) IS 'kept'",
    ] {
        write(&mut a, sql);
    }
    let before = fm_everywhere(&mut a, "fm");
    let oid = before.split(' ').next().unwrap().to_string();
    assert_eq!(
        before,
        format!("{oid} {oid} {oid} fm_{oid}"),
        "every surface names the same OID"
    );
    for sql in [
        "CREATE FUNCTION fa() RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "DROP FUNCTION fa()",
        "CREATE FUNCTION fb() RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "CREATE OR REPLACE FUNCTION fm(x int) RETURNS int LANGUAGE sql AS 'SELECT x + 1'",
    ] {
        write(&mut a, sql);
    }
    assert_eq!(fm_everywhere(&mut a, "fm"), before);
    write(&mut a, "ALTER FUNCTION fm(int) RENAME TO fz");
    assert_eq!(
        cells(
            &mut a,
            "SELECT oid || ' ' || 'fz'::regproc::oid FROM pg_proc WHERE proname = 'fz'"
        ),
        format!("{oid} {oid}")
    );
    assert_eq!(
        cells(
            &mut a,
            &format!("SELECT has_function_privilege({oid}, 'EXECUTE')")
        ),
        "true"
    );
    let catalog =
        spg_storage::Catalog::deserialize(&a.enter_read().snapshot()).expect("snapshot loads");
    let mut b = Engine::restore(catalog);
    assert_eq!(
        cells(&mut b, "SELECT oid FROM pg_proc WHERE proname = 'fz'"),
        oid
    );
    // Once the function is gone its number names nothing.
    write(&mut a, "DROP FUNCTION fz(int)");
    assert_eq!(
        cells(
            &mut a,
            &format!("SELECT has_function_privilege({oid}, 'EXECUTE') IS NULL")
        ),
        "true"
    );
    // A function created again is a new object with a new number.
    for drop in ["DROP FUNCTION fz(int)", "DROP FUNCTION fz"] {
        write(
            &mut a,
            "CREATE FUNCTION fz(x int) RETURNS int LANGUAGE sql AS 'SELECT x'",
        );
        let again = cells(&mut a, "SELECT oid FROM pg_proc WHERE proname = 'fz'");
        assert_ne!(again, oid, "{drop}");
        write(&mut a, drop);
        write(
            &mut a,
            "CREATE FUNCTION fz(x int) RETURNS int LANGUAGE sql AS 'SELECT x'",
        );
        assert_ne!(
            cells(&mut a, "SELECT oid FROM pg_proc WHERE proname = 'fz'"),
            again,
            "{drop}"
        );
        write(&mut a, drop);
    }
}

#[test]
fn two_transactions_creating_functions_get_two_oids() {
    let r = root();
    let mut a = r.connect();
    let mut b = r.connect();
    let ta = a.alloc_tx_id();
    let tb = b.alloc_tx_id();
    write_in(&mut a, ta, "BEGIN").unwrap();
    write_in(&mut b, tb, "BEGIN").unwrap();
    write_in(
        &mut a,
        ta,
        "CREATE FUNCTION f1() RETURNS int LANGUAGE sql AS 'SELECT 1'",
    )
    .unwrap();
    write_in(
        &mut b,
        tb,
        "CREATE FUNCTION f2() RETURNS int LANGUAGE sql AS 'SELECT 2'",
    )
    .unwrap();
    write_in(&mut b, tb, "COMMIT").unwrap();
    write_in(&mut a, ta, "COMMIT").unwrap();
    assert_eq!(
        cells(
            &mut a,
            "SELECT (SELECT oid FROM pg_proc WHERE proname = 'f2') < \
                    (SELECT oid FROM pg_proc WHERE proname = 'f1')"
        ),
        "true"
    );
}
