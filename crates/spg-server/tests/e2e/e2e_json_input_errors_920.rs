//! 9.2.0 — text that is not JSON is refused in PostgreSQL's words: a
//! DETAIL naming what was wrong, a CONTEXT showing the input up to it, and
//! a position under the literal. SPG said only `invalid input syntax for
//! type json`; it also took `01` and `1.` as numbers, refused a surrogate
//! pair (`"\uD83D\uDE00"`) and took `\u0000` into jsonb. Expected values
//! are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn json_input_errors_say_what_and_where() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let long = format!("[{}x]", "1,".repeat(60));
    let cases: Vec<(String, &str, &str, &str, &str)> = vec![
        (
            "SELECT 'n'::jsonb".into(),
            "22P02",
            "invalid input syntax for type json",
            "Token \"n\" is invalid.",
            "JSON data, line 1: n",
        ),
        (
            "SELECT '[1,'::json".into(),
            "22P02",
            "invalid input syntax for type json",
            "The input string ended unexpectedly.",
            "JSON data, line 1: [1,",
        ),
        (
            "SELECT '{\"a\" 1}'::jsonb".into(),
            "22P02",
            "invalid input syntax for type json",
            "Expected \":\", but found \"1\".",
            "JSON data, line 1: {\"a\" 1...",
        ),
        (
            "SELECT '{1:2}'::jsonb".into(),
            "22P02",
            "invalid input syntax for type json",
            "Expected string or \"}\", but found \"1\".",
            "JSON data, line 1: {1...",
        ),
        (
            "SELECT '{\"a\":1,}'::jsonb".into(),
            "22P02",
            "invalid input syntax for type json",
            "Expected string, but found \"}\".",
            "JSON data, line 1: {\"a\":1,}",
        ),
        (
            "SELECT '{\"a\":1 \"b\"}'::jsonb".into(),
            "22P02",
            "invalid input syntax for type json",
            "Expected \",\" or \"}\", but found \"\"b\"\".",
            "JSON data, line 1: {\"a\":1 \"b\"...",
        ),
        (
            "SELECT '[1 2]'::jsonb".into(),
            "22P02",
            "invalid input syntax for type json",
            "Expected \",\" or \"]\", but found \"2\".",
            "JSON data, line 1: [1 2...",
        ),
        (
            "SELECT '[1,]'::jsonb".into(),
            "22P02",
            "invalid input syntax for type json",
            "Expected JSON value, but found \"]\".",
            "JSON data, line 1: [1,]",
        ),
        (
            "SELECT '[1]]'::jsonb".into(),
            "22P02",
            "invalid input syntax for type json",
            "Expected end of input, but found \"]\".",
            "JSON data, line 1: [1]]",
        ),
        (
            "SELECT '01'::jsonb".into(),
            "22P02",
            "invalid input syntax for type json",
            "Token \"01\" is invalid.",
            "JSON data, line 1: 01",
        ),
        (
            "SELECT '1.5.5'::jsonb".into(),
            "22P02",
            "invalid input syntax for type json",
            "Token \".\" is invalid.",
            "JSON data, line 1: 1.5....",
        ),
        (
            "SELECT '\"a\\x\"'::json".into(),
            "22P02",
            "invalid input syntax for type json",
            "Escape sequence \"\\x\" is invalid.",
            "JSON data, line 1: \"a\\x...",
        ),
        (
            "SELECT '\"\\u12\"'::json".into(),
            "22P02",
            "invalid input syntax for type json",
            "\"\\u\" must be followed by four hexadecimal digits.",
            "JSON data, line 1: \"\\u12\"",
        ),
        (
            "SELECT '\"\\udc00\"'::jsonb".into(),
            "22P02",
            "invalid input syntax for type json",
            "Unicode low surrogate must follow a high surrogate.",
            "JSON data, line 1: \"\\udc00...",
        ),
        (
            "SELECT '\"\\ud800\\ud800\"'::jsonb".into(),
            "22P02",
            "invalid input syntax for type json",
            "Unicode high surrogate must not follow a high surrogate.",
            "JSON data, line 1: \"\\ud800\\ud800...",
        ),
        (
            "SELECT '\"\\u0000\"'::jsonb".into(),
            "22P05",
            "unsupported Unicode escape sequence",
            "\\u0000 cannot be converted to text.",
            "JSON data, line 1: \"\\u0000...",
        ),
        (
            "SELECT E'\"tab\\there\"'::jsonb".into(),
            "22P02",
            "invalid input syntax for type json",
            "Character with value 0x09 must be escaped.",
            "JSON data, line 1: \"tab...",
        ),
        (
            "SELECT E'[\\n1,\\n  x\\n]'::jsonb".into(),
            "22P02",
            "invalid input syntax for type json",
            "Token \"x\" is invalid.",
            "JSON data, line 3:   x",
        ),
        (
            format!("SELECT '{long}'::jsonb"),
            "22P02",
            "invalid input syntax for type json",
            "Token \"x\" is invalid.",
            "JSON data, line 1: ...1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,x...",
        ),
    ];
    for (sql, code, msg, detail, context) in &cases {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some(*code), "{sql}");
        assert_eq!(field(&e.body, b'M').as_deref(), Some(*msg), "{sql}");
        assert_eq!(field(&e.body, b'D').as_deref(), Some(*detail), "{sql}");
        assert_eq!(field(&e.body, b'W').as_deref(), Some(*context), "{sql}");
        let at = sql
            .find('\'')
            .map(|i| i + 1 - usize::from(sql.as_bytes()[i - 1] == b'E'));
        assert_eq!(field(&e.body, b'P'), at.map(|p| p.to_string()), "{sql}");
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT '\"\\uD83D\\uDE00\"'::jsonb, '\"\\ud800\"'::json, '[0, -0, 0.5, 1E+2, 1e-5]'::jsonb, \
             '\"\\udc00\"'::json, '\"\\ud800\\ud800\"'::json"
        ),
        "\"😀\"|\"\\ud800\"|[0, 0, 0.5, 100, 0.00001]|\"\\udc00\"|\"\\ud800\\ud800\""
    );
    ok(&mut s, "CREATE TABLE jt (j jsonb)");
    let msgs = query(&mut s, "INSERT INTO jt VALUES ('{\"a\":1,}')");
    let e = msgs.iter().find(|m| m.ty == b'E').expect("insert");
    assert_eq!(
        field(&e.body, b'D').as_deref(),
        Some("Expected string, but found \"}\".")
    );
    let _ = child.kill();
    let _ = child.wait();
}
