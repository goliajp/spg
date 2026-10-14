//! 9.2.0 — the text search parser's blank tokens, as PostgreSQL 18.6
//! reads them: what no other token takes, a run at a time (`, `, the `-`
//! between a hyphenated word's parts, the `_` that splits a word), listed
//! by `ts_debug` and `ts_parse`. A dotted name ends in a host only when its
//! last label is two letters or more (`e.fg`), else it is a file (`e.f`).
//! SPG listed no blank, kept `c_d` one word, called `e.f` a host, and had
//! no `ts_parse`.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn the_parser_lists_its_blank_tokens() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in [
        (
            "SELECT string_agg(alias || ':' || token, '|' ORDER BY ord) FROM ts_debug('english', 'The quick  brown, fox!') WITH ORDINALITY AS d(alias, description, token, dictionaries, dictionary, lexemes, ord)",
            "asciiword:The|blank: |asciiword:quick|blank:  |asciiword:brown|blank:, |asciiword:fox|blank:!",
        ),
        (
            "SELECT string_agg(alias || ':' || token, '|' ORDER BY ord) FROM ts_debug('simple', 'a-b c_d e.f e.fg _x') WITH ORDINALITY AS d(alias, description, token, dictionaries, dictionary, lexemes, ord)",
            "asciihword:a-b|hword_asciipart:a|blank:-|hword_asciipart:b|blank: |asciiword:c|blank:_|asciiword:d|blank: |file:e.f|blank: |host:e.fg|blank: _|asciiword:x",
        ),
        (
            "SELECT string_agg(tokid || ':' || token, '|' ORDER BY ord) FROM ts_parse('default', 'a b,  c') WITH ORDINALITY AS p(tokid, token, ord)",
            "1:a|12: |1:b|12:,  |1:c",
        ),
        (
            "SELECT to_tsvector('english', 'well-known foo-bar state-of-the-art, c_d a.b e.fg')",
            "'a.b':14 'art':11 'bar':6 'c':12 'd':13 'e.fg':15 'foo':5 'foo-bar':4 'known':3 'state':8 'state-of-the-art':7 'well':2 'well-known':1",
        ),
        (
            "SELECT count(*) FROM ts_debug('english', '  leading and trailing  ')",
            "7",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
