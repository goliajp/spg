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
             (SELECT objoid FROM pg_description WHERE classoid = 1255 AND objoid >= 16384) || ' ' || \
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

#[test]
fn an_enum_label_keeps_its_oid_whatever_happens_around_it() {
    let r = root();
    let mut a = r.connect();
    for sql in [
        "CREATE TYPE ea AS ENUM ('x')",
        "CREATE TYPE eb AS ENUM ('m', 'n')",
    ] {
        write(&mut a, sql);
    }
    let labels = |e: &mut Engine| {
        cells(
            e,
            "SELECT string_agg(enumlabel || '=' || oid, ' ' ORDER BY oid) FROM pg_enum \
             WHERE enumtypid = (SELECT oid FROM pg_type WHERE typname IN ('eb', 'er'))",
        )
    };
    let before = labels(&mut a);
    let n = before.split(' ').nth(1).unwrap().replace("n=", "");
    for sql in [
        "DROP TYPE ea",
        "ALTER TYPE eb ADD VALUE 'a' BEFORE 'm'",
        "CREATE TYPE e0 AS ENUM ('z')",
    ] {
        write(&mut a, sql);
    }
    let grown = labels(&mut a);
    assert!(grown.starts_with(&before), "{before} / {grown}");
    write(&mut a, "ALTER TYPE eb RENAME VALUE 'n' TO 'nn'");
    write(&mut a, "ALTER TYPE eb RENAME TO er");
    assert!(
        labels(&mut a).contains(&format!("nn={n}")),
        "{}",
        labels(&mut a)
    );
    let catalog =
        spg_storage::Catalog::deserialize(&a.enter_read().snapshot()).expect("snapshot loads");
    let mut b = Engine::restore(catalog);
    assert_eq!(labels(&mut b), labels(&mut a));
}

#[test]
fn a_schema_and_an_extension_keep_their_oids() {
    let r = root();
    let mut a = r.connect();
    for sql in [
        "CREATE SCHEMA sm",
        "CREATE EXTENSION pgcrypto",
        "CREATE TABLE sm.t (x int)",
    ] {
        write(&mut a, sql);
    }
    let seen = |e: &mut Engine| {
        cells(
            e,
            "SELECT (SELECT oid FROM pg_namespace WHERE nspname = 'sm') || ' ' || \
             (SELECT oid FROM pg_namespace WHERE nspname = 'sm')::regnamespace || ' ' || \
             (SELECT relnamespace FROM pg_class WHERE relname = 't') || ' ' || \
             (SELECT oid FROM pg_extension WHERE extname = 'pgcrypto')",
        )
    };
    let before = seen(&mut a);
    let n: Vec<&str> = before.split(' ').collect();
    assert_eq!((n[1], n[2]), ("sm", n[0]), "{before}");
    assert_ne!(n[0], n[3], "a schema and an extension share no OID");
    for sql in [
        "CREATE SCHEMA aa",
        "CREATE EXTENSION citext",
        "DROP SCHEMA aa",
        "DROP EXTENSION citext",
        "CREATE SCHEMA ab",
    ] {
        write(&mut a, sql);
    }
    assert_eq!(seen(&mut a), before);
    let catalog =
        spg_storage::Catalog::deserialize(&a.enter_read().snapshot()).expect("snapshot loads");
    let mut b = Engine::restore(catalog);
    assert_eq!(seen(&mut b), before);
    // Dropped and created again, each is a new object with a new number.
    let other = |e: &mut Engine| {
        cells(
            e,
            "SELECT (SELECT oid FROM pg_namespace WHERE nspname = 'ab') || ' ' || \
             (SELECT oid FROM pg_extension WHERE extname = 'citext')",
        )
    };
    write(&mut a, "CREATE EXTENSION citext");
    let first = other(&mut a);
    for sql in [
        "DROP SCHEMA ab",
        "DROP EXTENSION citext",
        "CREATE SCHEMA ab",
        "CREATE EXTENSION citext",
    ] {
        write(&mut a, sql);
    }
    let again = other(&mut a);
    let (f, g): (Vec<&str>, Vec<&str>) = (first.split(' ').collect(), again.split(' ').collect());
    assert!(f[0] != g[0] && f[1] != g[1], "{first} / {again}"); // A number that names nothing renders as the number (PG 18.6).
    write(&mut a, "DROP SCHEMA ab");
    assert_eq!(
        cells(&mut a, &format!("SELECT {}::regnamespace", g[0])),
        g[0]
    );
}

/// A label is keyed by its type's OID. When the second commit's type is
/// renumbered after the first's, its labels have to follow it, or the
/// catalog holds labels of a type that has another number now.
#[test]
fn a_renumbered_enum_keeps_its_labels() {
    let r = root();
    let mut a = r.connect();
    let mut b = r.connect();
    let ta = a.alloc_tx_id();
    let tb = b.alloc_tx_id();
    write_in(&mut a, ta, "BEGIN").unwrap();
    write_in(&mut b, tb, "BEGIN").unwrap();
    // `x` sits at a different position on each side, so the two labels
    // spelled alike took different numbers.
    write_in(&mut a, ta, "CREATE TYPE e1 AS ENUM ('w', 'x', 'y')").unwrap();
    write_in(&mut b, tb, "CREATE TYPE e2 AS ENUM ('x', 'z')").unwrap();
    write_in(&mut b, tb, "COMMIT").unwrap();
    write_in(&mut a, ta, "COMMIT").unwrap();
    assert_eq!(
        cells(
            &mut a,
            "SELECT string_agg(t.typname || '.' || e.enumlabel, ' ' ORDER BY t.typname, e.enumsortorder) \
             FROM pg_enum e JOIN pg_type t ON t.oid = e.enumtypid"
        ),
        "e1.w e1.x e1.y e2.x e2.z"
    );
    assert_eq!(
        cells(&mut a, "SELECT count(DISTINCT oid) FROM pg_enum"),
        "5"
    );
}
