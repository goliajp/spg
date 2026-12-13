//! v7.38 (read01, T18) — PG `U&'...'` Unicode string literals: `\XXXX` (4 hex),
//! `\+XXXXXX` (6 hex), `\\` → backslash, `''` → quote. Oracle: live PG 18.4.

use spg_engine::{Engine, QueryResult};

fn one(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap() {
        QueryResult::Rows { rows, .. } => match &rows[0].values[0] {
            spg_storage::Value::Text(s) => s.to_string(),
            spg_storage::Value::Int(n) => n.to_string(),
            v => format!("{v:?}"),
        },
        _ => panic!("rows"),
    }
}

#[test]
fn unicode_string_literals() {
    let mut e = Engine::new();
    assert_eq!(one(&mut e, r"SELECT U&'\00E9'"), "é");
    assert_eq!(one(&mut e, r"SELECT U&'d\0061t\+000061'"), "data");
    assert_eq!(one(&mut e, r"SELECT U&'A\0042C'"), "ABC");
    assert_eq!(one(&mut e, r"SELECT length(U&'\00E9')"), "1");
    assert_eq!(one(&mut e, r"SELECT U&'hello'"), "hello");
    assert_eq!(one(&mut e, r"SELECT U&'a\\b'"), r"a\b");
    // A plain `u`/`U` identifier or string is unaffected.
    assert_eq!(one(&mut e, "SELECT 'u' || 'x'"), "ux");
}

#[test]
fn unicode_strings_and_identifiers_take_their_escape_clause() {
    let mut e = Engine::new();
    for (sql, expected) in [
        ("SELECT U&'d!0061ta' UESCAPE '!'", "data"),
        ("SELECT U&'a!!b!+01F600' /* comment */ UESCAPE '!'", "a!b😀"),
        (r"SELECT U&'a''!0062\c' UESCAPE '!'", r"a'b\c"),
        ("SELECT U&'!D83D!DE00' UESCAPE '!'", "😀"),
        (r#"SELECT U&"d\0061ta" FROM (SELECT 1 AS data) s"#, "1"),
        (
            r#"SELECT U&"D!0041TA" UESCAPE '!' FROM (SELECT 1 AS "DATA") s"#,
            "1",
        ),
        ("SELECT U&'a' AS uescape", "a"),
        ("SELECT U&'a' uescapex", "a"),
    ] {
        assert_eq!(one(&mut e, sql), expected, "{sql}");
    }
    for escape in ["0", "", "ab", "+", " ", "💡"] {
        let sql = format!("SELECT U&'a' UESCAPE '{escape}'");
        let error = e.execute(&sql).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("invalid Unicode escape character"),
            "{sql}: {error}"
        );
    }
    for (sql, text) in [
        (
            "SELECT U&'z!0000' UESCAPE '!'",
            "invalid Unicode escape value",
        ),
        ("SELECT U&'!Z000' UESCAPE '!'", "invalid Unicode escape"),
        (
            "SELECT U&'a' UESCAPE",
            "UESCAPE must be followed by a simple string literal",
        ),
    ] {
        let error = e.execute(sql).unwrap_err();
        assert!(error.to_string().contains(text), "{sql}: {error}");
    }

    let error = e.execute("SELECT U&'!Z000' UESCAPE '!'").unwrap_err();
    let wire = spg_engine::error_fields::WireError::of(&error);
    assert_eq!(wire.sqlstate, "42601");
    assert_eq!(wire.message, "invalid Unicode escape");
    assert_eq!(
        wire.hint.as_deref(),
        Some(r"Unicode escapes must be \XXXX or \+XXXXXX.")
    );
}
