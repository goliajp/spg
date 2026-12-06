use spg_engine::{Engine, QueryResult, sqlstate::error_to_wire};
use spg_storage::Value;

fn scalar(e: &mut Engine, sql: &str) -> Value<'static> {
    let QueryResult::Rows { mut rows, .. } = e.execute(sql).unwrap() else {
        panic!("expected rows from {sql}");
    };
    assert_eq!(rows.len(), 1);
    rows.pop().unwrap().values.remove(0)
}

#[test]
fn create_schema_builds_multiple_tables_and_binds_their_names() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE public.parent (id int PRIMARY KEY)")
        .unwrap();
    e.execute("SET search_path TO public").unwrap();
    e.execute(
        "CREATE SCHEMA \"New Schema\"
            CREATE TABLE parent (id int PRIMARY KEY)
            CREATE TABLE \"New Schema\".\"Child\" (id int REFERENCES parent)",
    )
    .unwrap();
    e.execute("INSERT INTO \"New Schema\".parent VALUES (42)")
        .unwrap();
    e.execute("INSERT INTO \"New Schema\".\"Child\" VALUES (42)")
        .unwrap();
    assert_eq!(
        scalar(&mut e, "SELECT id FROM \"New Schema\".\"Child\""),
        Value::Int(42)
    );
    assert_eq!(
        scalar(&mut e, "SELECT count(*) FROM parent"),
        Value::BigInt(0)
    );
    assert_eq!(scalar(&mut e, "SHOW search_path"), Value::text("public"));
}

#[test]
fn create_schema_discards_earlier_tables_if_a_later_table_fails() {
    let mut e = Engine::new();
    for (sql, state) in [
        (
            "CREATE SCHEMA gone CREATE TABLE t (id int) CREATE TABLE t (other int)",
            "42P07",
        ),
        (
            "CREATE SCHEMA gone CREATE TABLE t (id int) CREATE TABLE public.t (other int)",
            "42P15",
        ),
    ] {
        assert_eq!(error_to_wire(&e.execute(sql).unwrap_err()).0, state);
        assert_eq!(
            scalar(
                &mut e,
                "SELECT count(*) FROM pg_namespace WHERE nspname = 'gone'"
            ),
            Value::BigInt(0)
        );
        assert_eq!(
            scalar(&mut e, "SELECT count(*) FROM pg_class WHERE relname = 't'"),
            Value::BigInt(0)
        );
    }
}

#[test]
fn create_schema_tables_roll_back_with_the_transaction() {
    let mut e = Engine::new();
    e.execute("BEGIN").unwrap();
    e.execute("CREATE SCHEMA gone CREATE TABLE t (id int PRIMARY KEY)")
        .unwrap();
    e.execute("INSERT INTO gone.t VALUES (7)").unwrap();
    assert_eq!(scalar(&mut e, "SELECT id FROM gone.t"), Value::Int(7));
    e.execute("ROLLBACK").unwrap();
    assert_eq!(
        scalar(
            &mut e,
            "SELECT count(*) FROM pg_namespace WHERE nspname = 'gone'"
        ),
        Value::BigInt(0)
    );
}

#[test]
fn create_schema_rejects_invalid_and_unsupported_schema_elements() {
    let mut e = Engine::new();
    for (sql, state) in [
        (
            "CREATE SCHEMA IF NOT EXISTS gone CREATE TABLE t (id int)",
            "0A000",
        ),
        (
            "CREATE SCHEMA gone CREATE TABLE t (id int) CREATE TEMP TABLE x (id int)",
            "42P16",
        ),
        (
            "CREATE SCHEMA gone CREATE TABLE t (id int) CREATE OR REPLACE VIEW v AS SELECT id FROM t",
            "42601",
        ),
        (
            "CREATE SCHEMA gone CREATE TABLE t AS SELECT 1 AS id",
            "42601",
        ),
    ] {
        assert_eq!(error_to_wire(&e.execute(sql).unwrap_err()).0, state);
        assert_eq!(
            scalar(
                &mut e,
                "SELECT count(*) FROM pg_namespace WHERE nspname = 'gone'"
            ),
            Value::BigInt(0)
        );
    }
}
