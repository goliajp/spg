//! 9.2.0 — `char(n)` compared with a `text` operand takes text's operator,
//! as PostgreSQL 18.6 resolves it: the char side loses its trailing blanks
//! and the text side keeps its own, so `'ab'::char(5) = 'ab '::text` is
//! false. SPG trimmed both sides. Beside an untyped literal or a varchar
//! the comparison stays blank-insensitive, and LIKE keeps the padding.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_char_beside_text_compares_as_text() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in [
        (
            "SELECT concat_ws('|', 'ab'::char(5) = 'ab '::text, 'ab'::char(5) = 'ab'::text, \
             'ab'::char(5) <> 'ab '::text, 'ab '::text = 'ab'::char(5))",
            "f|t|t|f",
        ),
        (
            "SELECT concat_ws('|', 'ab'::char(5) < 'ab '::text, 'ab'::char(5) > 'ab'::text, \
             'ab '::text > 'ab'::char(5), 'ab'::char(5) <= 'ab '::text)",
            "t|f|t|t",
        ),
        (
            "SELECT concat_ws('|', 'ab'::char(5) = 'ab ', 'ab'::char(5) = 'ab '::varchar, \
             'ab'::char(5) in ('ab '::text, 'x'::text), 'ab'::char(5) like 'ab %'::text, \
             'ab'::char(5) like 'ab'::text)",
            "t|t|t|t|f",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    ok(
        &mut s,
        "CREATE TABLE bc (k int, c char(5), t text, v varchar(5))",
    );
    ok(
        &mut s,
        "INSERT INTO bc VALUES (1, 'ab', 'ab', 'ab'), (2, 'ab', 'ab ', 'ab '), (3, 'cd', 'cd  ', 'cd')",
    );
    for (sql, want) in [
        (
            "SELECT string_agg(concat_ws('|', c = t, c = v, t = c, c < t, c IS DISTINCT FROM t), ',' ORDER BY k) FROM bc",
            "t|t|t|f|f,f|t|f|t|t,f|t|f|t|t",
        ),
        ("SELECT count(*) FROM bc WHERE c = 'ab '::text", "0"),
        ("SELECT count(*) FROM bc WHERE c = t", "1"),
        ("SELECT count(*) FROM bc WHERE c <> t", "2"),
        ("SELECT count(*) FROM bc WHERE c = v", "3"),
        ("SELECT count(*) FROM bc WHERE c = 'ab '", "2"),
        (
            "SELECT count(*) FROM bc WHERE c = ANY (ARRAY['ab ', 'cd']::text[])",
            "1",
        ),
        (
            "SELECT count(*) FROM bc WHERE c = ANY (ARRAY['ab', 'cd'])",
            "3",
        ),
        ("SELECT count(*) FROM bc a JOIN bc b ON a.c = b.t", "2"),
        ("SELECT count(*) FROM bc a JOIN bc b ON a.t = b.c", "2"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    let _ = child.kill();
    let _ = child.wait();
}
