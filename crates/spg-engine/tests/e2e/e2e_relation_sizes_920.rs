//! 9.2.0 — the relation size functions report what a relation occupies in
//! SPG: an index's size is its own, not NULL; `fsm`, `vm` and `init`, which
//! SPG does not have, are 0, and another fork name is PostgreSQL 18.6's
//! refusal; a name of no relation is refused, an oid of none is NULL, and
//! a relation that stores nothing here (a view) weighs 0.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn one(e: &mut Engine, sql: &str) -> Vec<Value<'static>> {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows[0].values.clone(),
        other => panic!("{sql}: {other:?}"),
    }
}

fn int(v: &Value<'_>) -> i64 {
    match v {
        Value::BigInt(n) => *n,
        other => panic!("not a size: {other:?}"),
    }
}

fn refused(e: &mut Engine, sql: &str) -> String {
    let err = e.execute(sql).expect_err(sql);
    let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
    format!("{code}: {msg}")
}

#[test]
fn sizes_are_what_spg_holds() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE e3 (a int PRIMARY KEY, b text)",
        "CREATE INDEX e3_b ON e3 (b)",
        "CREATE VIEW ev AS SELECT 1 AS x",
        "INSERT INTO e3 SELECT g, 'row ' || g FROM generate_series(1, 500) g",
    ] {
        e.execute(sql).unwrap();
    }
    let v = one(
        &mut e,
        "SELECT pg_relation_size('e3'), pg_table_size('e3'), pg_indexes_size('e3'), \
         pg_total_relation_size('e3'), pg_relation_size('e3_b'), \
         pg_relation_size('e3_b'::regclass), pg_indexes_size('e3_b'), \
         pg_total_relation_size('e3_b')",
    );
    let [
        heap,
        table,
        indexes,
        total,
        index,
        index_by_oid,
        index_indexes,
        index_total,
    ] = v.iter().map(int).collect::<Vec<_>>()[..]
    else {
        panic!("{v:?}");
    };
    assert!(heap > 0 && index > 0, "{v:?}");
    assert_eq!((table, total, index_by_oid), (heap, heap + indexes, index));
    assert!(indexes >= index);
    assert_eq!((index_indexes, index_total), (0, index));
    let oid = one(&mut e, "SELECT oid FROM pg_class WHERE relname = 'e3_b'");
    let by_oid = one(
        &mut e,
        &format!("SELECT pg_relation_size({})", int(&oid[0])),
    );
    assert_eq!(int(&by_oid[0]), index);
    let forks = one(
        &mut e,
        "SELECT pg_relation_size('e3', 'main'), pg_relation_size('e3', 'fsm'), \
         pg_relation_size('e3', 'vm'), pg_relation_size('e3', 'init'), \
         pg_relation_size('e3', NULL), pg_relation_size('ev'), pg_table_size('ev'), \
         pg_relation_size(1)",
    );
    assert_eq!(
        forks,
        [
            Value::BigInt(heap),
            Value::BigInt(0),
            Value::BigInt(0),
            Value::BigInt(0),
            Value::Null,
            Value::BigInt(0),
            Value::BigInt(0),
            Value::Null,
        ]
    );
    assert_eq!(
        refused(&mut e, "SELECT pg_relation_size('e3', 'bogus')"),
        "22023: invalid fork name\nHINT:  Valid fork names are \"main\", \"fsm\", \"vm\", and \"init\"."
    );
    assert_eq!(
        refused(&mut e, "SELECT pg_relation_size('nosuch')"),
        "42P01: relation \"nosuch\" does not exist"
    );
}
