//! 9.2.0 — a hyphen beside digits, as PostgreSQL 18.6's text search
//! parser reads it: only parts with a letter join a hyphenated word, a
//! `-digits` after a lone word or number is a signed number (`x-1` is
//! `x` and `-1`, `12-34` is `12` and `-34`), one after a hyphenated word
//! is a blank and an unsigned number, and `-1.5` is a float. SPG made
//! every such run one hyphenated word and called `-1.5` scientific.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_hyphen_beside_digits_is_read_as_pg_reads_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in [
        (
            "SELECT string_agg(alias || ':' || token, '|' ORDER BY ord) FROM ts_debug('simple', 'x-1') WITH ORDINALITY AS d(alias, description, token, dictionaries, dictionary, lexemes, ord)",
            "asciiword:x|int:-1",
        ),
        (
            "SELECT string_agg(alias || ':' || token, '|' ORDER BY ord) FROM ts_debug('simple', 'x-1a') WITH ORDINALITY AS d(alias, description, token, dictionaries, dictionary, lexemes, ord)",
            "numhword:x-1a|hword_asciipart:x|blank:-|hword_numpart:1a",
        ),
        (
            "SELECT string_agg(alias || ':' || token, '|' ORDER BY ord) FROM ts_debug('simple', 'x1-2') WITH ORDINALITY AS d(alias, description, token, dictionaries, dictionary, lexemes, ord)",
            "numword:x1|int:-2",
        ),
        (
            "SELECT string_agg(alias || ':' || token, '|' ORDER BY ord) FROM ts_debug('simple', '1-x') WITH ORDINALITY AS d(alias, description, token, dictionaries, dictionary, lexemes, ord)",
            "uint:1|blank:-|asciiword:x",
        ),
        (
            "SELECT string_agg(alias || ':' || token, '|' ORDER BY ord) FROM ts_debug('simple', 'a-b-1') WITH ORDINALITY AS d(alias, description, token, dictionaries, dictionary, lexemes, ord)",
            "asciihword:a-b|hword_asciipart:a|blank:-|hword_asciipart:b|blank:-|uint:1",
        ),
        (
            "SELECT string_agg(alias || ':' || token, '|' ORDER BY ord) FROM ts_debug('simple', 'a1-b') WITH ORDINALITY AS d(alias, description, token, dictionaries, dictionary, lexemes, ord)",
            "numhword:a1-b|hword_numpart:a1|blank:-|hword_asciipart:b",
        ),
        (
            "SELECT string_agg(alias || ':' || token, '|' ORDER BY ord) FROM ts_debug('simple', 'x-1.5') WITH ORDINALITY AS d(alias, description, token, dictionaries, dictionary, lexemes, ord)",
            "asciiword:x|float:-1.5",
        ),
        (
            "SELECT string_agg(alias || ':' || token, '|' ORDER BY ord) FROM ts_debug('simple', '12-34') WITH ORDINALITY AS d(alias, description, token, dictionaries, dictionary, lexemes, ord)",
            "uint:12|int:-34",
        ),
        (
            "SELECT string_agg(alias || ':' || token, '|' ORDER BY ord) FROM ts_debug('simple', '-1.5 -7 x-y-z 1-2-3 a-1-b') WITH ORDINALITY AS d(alias, description, token, dictionaries, dictionary, lexemes, ord)",
            "float:-1.5|blank: |int:-7|blank: |asciihword:x-y-z|hword_asciipart:x|blank:-|hword_asciipart:y|blank:-|hword_asciipart:z|blank: |uint:1|int:-2|int:-3|blank: |asciiword:a|int:-1|blank:-|asciiword:b",
        ),
        (
            "SELECT to_tsvector('simple', 'x-1 a-b-1 12-34 1-x')",
            "'-1':2 '-34':8 '1':6,9 '12':7 'a':4 'a-b':3 'b':5 'x':1,10",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
