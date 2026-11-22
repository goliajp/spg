//! v7.37.24 (24.6) — widened pg_proc shape (20 PG-canonical
//! columns). ORM compilers and pgAdmin's function browser query
//! prolang / provolatile / proretset / proisstrict to dispatch
//! encoders or fold constant expressions; the new shape exposes
//! the same columns PG does.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn rows(e: &mut Engine, sql: &str) -> Vec<Vec<Value<'static>>> {
    let r = e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
    let QueryResult::Rows { rows, .. } = r else {
        panic!("expected Rows");
    };
    rows.into_iter().map(|r| r.values).collect()
}

#[test]
fn pg_proc_emits_pg_canonical_columns() {
    let mut e = Engine::new();
    let r = e.execute("SELECT * FROM pg_catalog.pg_proc").unwrap();
    let QueryResult::Rows { columns, .. } = r else {
        panic!("expected Rows");
    };
    let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
    for must in [
        "oid",
        "proname",
        "pronamespace",
        "proowner",
        "prolang",
        "procost",
        "prorows",
        "provariadic",
        "prokind",
        "prosecdef",
        "proleakproof",
        "proisstrict",
        "proretset",
        "provolatile",
        "proparallel",
        "pronargs",
        "pronargdefaults",
        "prorettype",
        "proargtypes",
        "prosrc",
    ] {
        assert!(
            names.contains(&must),
            "pg_proc missing column {must}, got {names:?}"
        );
    }
}

#[test]
fn pg_proc_provolatile_v_for_now_random_current_timestamp() {
    let mut e = Engine::new();
    let rs = rows(&mut e, "SELECT * FROM pg_catalog.pg_proc");
    // v7.39 (round 543) — PG18's positions. prosupport landed at 8,
    // where PG keeps it, and five more before prosrc; these indices
    // were reading SPG's narrower layout.
    // Position: 1=proname, 14=provolatile. (current_timestamp is a
    // parser keyword in PG, not a pg_proc row.)
    // as PostgreSQL 18.6 has them: now() is stable, the same through a transaction
    for (name, want) in [("now", b's'), ("random", b'v'), ("gen_random_uuid", b'v')] {
        let row = rs
            .iter()
            .find(|r| matches!(&r[1], Value::Text(s) if s.as_ref() == name))
            .unwrap_or_else(|| panic!("missing pg_proc row for {name}"));
        assert!(
            matches!(&row[14], Value::Char1(b) if *b == want),
            "provolatile for {name}: {:?}",
            row[14]
        );
    }
}

#[test]
fn pg_proc_provolatile_i_for_pure_scalars() {
    let mut e = Engine::new();
    let rs = rows(&mut e, "SELECT * FROM pg_catalog.pg_proc");
    // upper / lower / length / abs are pure → 'i' immutable.
    let immutable_names = ["upper", "lower", "length", "sqrt"];
    for name in &immutable_names {
        let row = rs
            .iter()
            .find(|r| matches!(&r[1], Value::Text(s) if s.as_ref() == *name))
            .unwrap_or_else(|| panic!("missing pg_proc row for {name}"));
        assert!(
            matches!(&row[14], Value::Char1(b) if *b == b'i'),
            "provolatile for {name} should be 'i', got {:?}",
            row[14]
        );
    }
}

#[test]
fn pg_proc_prolang_is_postgresqls() {
    let mut e = Engine::new();
    // internal (12) for most, SQL (14) for one written in SQL, C (13) for an
    // encoding conversion in a library of its own; PostgreSQL 18.6's values
    let rs = rows(
        &mut e,
        "SELECT oid, prolang FROM pg_catalog.pg_proc WHERE oid IN (1707, 1708, 4302) ORDER BY oid",
    );
    let langs: Vec<&Value> = rs.iter().map(|r| &r[1]).collect();
    assert_eq!(
        langs,
        [&Value::BigInt(12), &Value::BigInt(14), &Value::BigInt(13)]
    );
}

#[test]
fn pg_proc_prosrc_is_postgresqls() {
    let mut e = Engine::new();
    // the internal name, which is not always the function's; empty for a
    // body stored parsed
    let rs = rows(
        &mut e,
        "SELECT prosrc FROM pg_catalog.pg_proc WHERE oid IN (1299, 1317, 1707, 1708) ORDER BY oid",
    );
    let srcs: Vec<String> = (rs.iter())
        .map(|r| match &r[0] {
            Value::Text(s) => s.to_string(),
            other => panic!("prosrc {other:?}"),
        })
        .collect();
    assert_eq!(srcs, ["now", "textlen", "numeric_round", ""]);
}
