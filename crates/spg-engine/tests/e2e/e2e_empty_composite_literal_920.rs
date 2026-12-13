use spg_engine::{Engine, QueryResult, eval::value_to_text, sqlstate::error_to_wire};
use spg_storage::Value;

fn one_row(e: &mut Engine, sql: &str) -> Vec<Value<'static>> {
    let result = e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    let QueryResult::Rows { mut rows, .. } = result else {
        panic!("{sql}: expected rows");
    };
    assert_eq!(rows.len(), 1, "{sql}");
    rows.remove(0).values
}

#[test]
fn zero_field_type_accepts_an_empty_record_literal() {
    let mut e = Engine::new();
    e.execute("CREATE TYPE g8_empty AS ()").unwrap();
    let values = one_row(
        &mut e,
        "SELECT '()'::g8_empty, ' () '::g8_empty, NULL::g8_empty",
    );
    assert_eq!(values.len(), 3);
    assert_eq!(value_to_text(&values[0]), "()");
    assert_eq!(value_to_text(&values[1]), "()");
    assert_eq!(values[2], Value::Null);
}

#[test]
fn zero_field_type_rejects_literals_with_fields() {
    let mut e = Engine::new();
    e.execute("CREATE TYPE g8_empty AS ()").unwrap();
    for literal in ["(x)", "(,)", "( )"] {
        let sql = format!("SELECT '{literal}'::g8_empty");
        let err = e.execute(&sql).expect_err(&sql);
        let (code, msg) = error_to_wire(&err);
        assert_eq!(code, "22P02", "{sql}: {msg}");
        assert!(
            msg.contains(&format!("malformed record literal: \"{literal}\"")),
            "{sql}: {msg}"
        );
    }
}

#[test]
fn one_field_record_keeps_null_and_empty_text_after_restore() {
    let mut e = Engine::new();
    e.execute("CREATE TYPE g8_one AS (a text)").unwrap();
    e.execute("CREATE TABLE g8_saved (r g8_one)").unwrap();
    e.execute("INSERT INTO g8_saved VALUES ('()')").unwrap();
    let mut restored = Engine::restore_envelope(&e.snapshot()).unwrap();
    let values = one_row(
        &mut restored,
        r#"SELECT r, (r).a, ('()'::g8_one).a, ('("")'::g8_one).a, ('(x)'::g8_one).a FROM g8_saved"#,
    );
    assert_eq!(values.len(), 5);
    assert_eq!(value_to_text(&values[0]), "()");
    assert_eq!(
        values[1..],
        [Value::Null, Value::Null, Value::text(""), Value::text("x")]
    );
}
