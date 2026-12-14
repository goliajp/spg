//! MySQL's JSON_QUOTE takes a character string only. A binary string, a
//! literal (`_binary 'a'`, `x'61'`), a cast or a binary column, it refuses
//! with 3144 (22032), and any other type with 3064 (HY000). SPG quoted
//! `_binary 'a'` and answered the others with "FUNCTION … does not exist".

use super::both::{Answer, prepared, rows, text};
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok, spawn};

#[test]
fn mysql_json_quote_takes_a_character_string_only() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "json_quote_binary");
    exec_ok(
        &mut s,
        "CREATE TABLE j (vb varbinary(9), v varchar(9), n int)",
    );
    exec_ok(&mut s, "INSERT INTO j VALUES ('a', 'c', 5)");
    // measured on MySQL 9.7.4, both protocols
    let binary = || {
        let msg = "Cannot create a JSON value from a string with CHARACTER SET 'binary'.";
        Answer::Error(3144, "22032".to_owned(), msg.to_owned())
    };
    let typed = || {
        let msg = "Incorrect type for argument 1 in function json_quote.";
        Answer::Error(3064, "HY000".to_owned(), msg.to_owned())
    };
    let refused = [
        ("SELECT json_quote(_binary 'a')", binary()),
        ("SELECT json_quote(x'61')", binary()),
        ("SELECT json_quote(CAST('a' AS BINARY))", binary()),
        ("SELECT json_quote(BINARY 'a')", binary()),
        ("SELECT json_quote(vb) FROM j", binary()),
        ("SELECT json_quote(1)", typed()),
        ("SELECT json_quote(1.5)", typed()),
        ("SELECT json_quote(n) FROM j", typed()),
    ];
    for (sql, want) in refused {
        assert_eq!(text(&mut s, sql), want, "{sql}");
        assert_eq!(prepared(&mut s, sql), want, "{sql} (prepared)");
    }
    let quoted = [
        ("SELECT json_quote('a')", "\"a\""),
        ("SELECT json_quote(v) FROM j", "\"c\""),
        ("SELECT json_quote('a' COLLATE utf8mb4_bin)", "\"a\""),
        (
            "SELECT json_quote(CONVERT(_binary 'a' USING utf8mb4))",
            "\"a\"",
        ),
        ("SELECT json_quote(NULL)", "N"),
    ];
    for (sql, want) in quoted {
        assert_eq!(text(&mut s, sql), Answer::Text(rows(&[want])), "{sql}");
    }
}
