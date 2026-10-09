//! 9.2.0 — `||` between typed text and a jsonb, or text and a json, is text
//! concatenation of the value's text output.
//!
//! SPG read every `||` with a json side as jsonb's merge and refused the
//! text: `'a='::text || '{"a":1}'::jsonb` said `invalid JSON lhs for
//! concat`. An untyped literal beside a jsonb is still read as jsonb, and
//! one that is no json is refused as its cast would be. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn text_beside_json_concatenates_as_text() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(
        &mut s,
        "CREATE TABLE j (t text, v varchar(9), b jsonb, p json)",
    );
    ok(
        &mut s,
        r#"INSERT INTO j VALUES ('k=', 'x', '{"a":1}', '{"a":1}')"#,
    );
    for (sql, want) in [
        (r#"SELECT 'a='::text || '{"a":1}'::jsonb"#, r#"a={"a": 1}"#),
        (r#"SELECT '{"a":1}'::jsonb || 'b'::text"#, r#"{"a": 1}b"#),
        (
            r#"SELECT pg_typeof('a='::text || '{"a":1}'::jsonb)"#,
            "text",
        ),
        (
            r#"SELECT '{"a":1}'::jsonb || '{"b":2}'"#,
            r#"{"a": 1, "b": 2}"#,
        ),
        (r#"SELECT 'a'::text || '{"a":1}'::json"#, r#"a{"a":1}"#),
        (
            "SELECT t || b, v || b, b || v, t || p FROM j",
            r#"k={"a": 1}|x{"a": 1}|{"a": 1}x|k={"a":1}"#,
        ),
        ("SELECT (NULL::text || b) IS NULL FROM j", "t"),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
    let e = err(&mut s, r#"SELECT 'a=' || '{"a":1}'::jsonb"#);
    assert!(e.contains("invalid input syntax for type json"), "{e}");
    child.kill().unwrap();
    child.wait().unwrap();
}
