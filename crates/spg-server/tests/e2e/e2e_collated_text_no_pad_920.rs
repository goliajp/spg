//! 9.2.0 — text keeps its trailing blanks under any declared collation,
//! as PostgreSQL 18.6 compares it: `t COLLATE "en_US.utf8" = 'ab'` does
//! not match `'ab '`, and `c = 'ab  '::text` for a collated `char(5)` is
//! false. SPG treated every declared collation name as a padding one.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn collated_text_keeps_its_trailing_blanks() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE ce (k int, c char(5) COLLATE \"en_US.utf8\", t text COLLATE \"en_US.utf8\")",
        "INSERT INTO ce VALUES (1, 'ab', 'ab'), (2, 'cd', 'ab '), (3, 'ab   ', 'cd'), (4, 'abc', 'ab  ')",
        "CREATE TABLE cc (k int, c char(5) COLLATE \"C\", t text COLLATE \"C\")",
        "INSERT INTO cc SELECT * FROM ce",
        "CREATE TABLE ci (k int, t text COLLATE \"en_US.utf8\")",
        "INSERT INTO ci SELECT k, t FROM ce",
        "CREATE INDEX ON ci (t)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT concat_ws('|', (SELECT count(*) FROM ce WHERE c = 'ab  '::text), \
             (SELECT count(*) FROM ce WHERE 'ab  '::text = c), \
             (SELECT count(*) FROM ce WHERE c < 'ab '::text), \
             (SELECT count(*) FROM ce WHERE c = 'ab'::text), (SELECT count(*) FROM ce WHERE c = 'ab  '))",
            "0|0|2|2|2",
        ),
        (
            "SELECT concat_ws('|', (SELECT count(*) FROM cc WHERE c = 'ab  '::text), \
             (SELECT count(*) FROM cc WHERE c <> 'ab '::text), (SELECT count(*) FROM cc WHERE c = 'ab'))",
            "0|4|2",
        ),
        (
            "SELECT concat_ws('|', (SELECT count(*) FROM ce WHERE t = 'ab'), \
             (SELECT count(*) FROM ce WHERE t = 'ab '), (SELECT count(*) FROM cc WHERE t = 'ab'), \
             (SELECT count(*) FROM ci WHERE t = 'ab'), (SELECT count(*) FROM ci WHERE t = 'ab  '))",
            "1|1|1|1|1",
        ),
        (
            "SELECT concat_ws('|', ('ab'::char(5) COLLATE \"en_US.utf8\") = 'ab '::text, \
             'ab'::char(5) = ('ab '::text COLLATE \"C\"), ('a'::text COLLATE \"en_US.utf8\") = 'a ', \
             ('a' COLLATE \"C\") = 'a ', 'ab'::char(5) = ('ab ' COLLATE \"C\"), \
             ('ab '::text COLLATE \"C\") = 'ab'::char(5), 'ab'::char(5) < ('ab '::text COLLATE \"C\"))",
            "f|f|f|f|t|f|t",
        ),
        (
            "SELECT string_agg(concat_ws('|', c = t, t = c, c < t), ',' ORDER BY k) FROM ce",
            "t|t|f,f|f|f,f|f|t,f|f|f",
        ),
        ("SELECT count(*) FROM ce a JOIN ce b ON a.c = b.t", "3"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    let _ = child.kill();
    let _ = child.wait();
}
