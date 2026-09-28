//! 9.2.0 — a user type keeps the OID it was given.
//!
//! Type OIDs were computed from each type's position among the others, so
//! dropping one type, or creating one whose name sorts first, moved every
//! type after it — and every column's `atttypid` with it — and a client
//! that caches type OIDs read one type as another. PostgreSQL 18.6 never
//! changes an OID once given.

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
