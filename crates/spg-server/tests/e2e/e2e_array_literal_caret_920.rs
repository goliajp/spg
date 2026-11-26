//! 9.2.0 — an array literal PostgreSQL 18.6 will not read is refused with
//! the caret under the literal, also when the literal or the DETAIL holds
//! quotes (`'{a"b}'`, `Unexpected "}" character.`) and when it stands
//! beside an array in `||`.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_malformed_array_literal_is_refused_at_the_literal() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, literal, detail) in [
        (
            "select '{1,2,}'::int[]",
            "'{1,2,}'",
            "Unexpected \"}\" character.",
        ),
        (
            "select '{a\"b}'::text[]",
            "'{a\"b}'",
            "Incorrectly quoted array element.",
        ),
        (
            "select '{,}'::text[]",
            "'{,}'",
            "Unexpected \",\" character.",
        ),
        (
            "select array['{\"a\":1}'::jsonb] || '{\"b\":2}'",
            "'{\"b\":2}'",
            "Incorrectly quoted array element.",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect("refused");
        let at = sql.find(literal).unwrap() + 1;
        assert_eq!(field(&e.body, b'C').as_deref(), Some("22P02"), "{sql}");
        assert_eq!(field(&e.body, b'D').as_deref(), Some(detail), "{sql}");
        assert_eq!(field(&e.body, b'P'), Some(at.to_string()), "{sql}");
    }
    let _ = child.kill();
}
