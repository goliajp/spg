//! v7.37.17 (17.6 siblings) — jsonb_path_exists + jsonb_path_match.

use spg_engine::{Engine, QueryResult};

fn first(e: &mut Engine, sql: &str) -> spg_storage::Value<'static> {
    let r = e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
    let QueryResult::Rows { rows, .. } = r else {
        panic!("expected Rows");
    };
    rows[0].values[0].clone()
}

fn as_bool(v: &spg_storage::Value<'_>) -> bool {
    match v {
        spg_storage::Value::Bool(b) => *b,
        other => panic!("expected Bool, got {other:?}"),
    }
}

#[test]
fn path_exists_finds_key() {
    let mut e = Engine::new();
    assert!(as_bool(&first(
        &mut e,
        r#"SELECT jsonb_path_exists('{"a": {"b": 1}}', '$.a.b')"#
    )));
    assert!(!as_bool(&first(
        &mut e,
        r#"SELECT jsonb_path_exists('{"a": 1}', '$.missing')"#
    )));
}

#[test]
fn path_exists_array_wildcard() {
    let mut e = Engine::new();
    assert!(as_bool(&first(
        &mut e,
        r#"SELECT jsonb_path_exists('{"items": [1, 2, 3]}', '$.items[*]')"#
    )));
    // Empty array: wildcard matches nothing.
    assert!(!as_bool(&first(
        &mut e,
        r#"SELECT jsonb_path_exists('{"items": []}', '$.items[*]')"#
    )));
}

#[test]
fn path_match_boolean_result() {
    let mut e = Engine::new();
    assert!(as_bool(&first(
        &mut e,
        r#"SELECT jsonb_path_match('{"a": 5}', '$.a == 5')"#
    )));
    // PG 18.6 wants exactly one boolean: a number, or no item at all,
    // is 22038 "single boolean result is expected"
    for path in ["$.a", "$.b"] {
        let sql = format!(r#"SELECT jsonb_path_match('{{"a": 5}}', '{path}')"#);
        let err = e.execute(&sql).expect_err(&sql);
        let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
        assert_eq!(
            (&*code, msg.as_str()),
            ("22038", "single boolean result is expected")
        );
    }
}

#[test]
fn json_variants_work() {
    let mut e = Engine::new();
    assert!(as_bool(&first(
        &mut e,
        r#"SELECT json_path_exists('{"x": 1}', '$.x')"#
    )));
}

#[test]
fn path_exists_null_passthrough() {
    let mut e = Engine::new();
    assert!(matches!(
        first(&mut e, "SELECT jsonb_path_exists(NULL::jsonb, '$.a')"),
        spg_storage::Value::Null
    ));
    assert!(matches!(
        first(
            &mut e,
            r#"SELECT jsonb_path_exists('{"a": 1}', NULL::jsonpath)"#
        ),
        spg_storage::Value::Null
    ));
    // jsonb_path_exists takes no text target, as in PG
    assert!(
        e.execute("SELECT jsonb_path_exists(NULL::text, '$.a')")
            .is_err()
    );
}
