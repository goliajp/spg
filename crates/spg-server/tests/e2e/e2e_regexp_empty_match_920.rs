//! 9.2.0 — an empty regex match moves the scan on by one character without
//! losing it. `regexp_replace('abc', 'x*', '-', 'g')` is `-a-b-c-` on
//! PostgreSQL 18.6; SPG skipped the character after each empty match and
//! answered `----`, and `regexp_split_to_array('abc', 'x*')` came back as
//! four empty strings instead of `{a,b,c}`. Expected values are
//! PostgreSQL 18.6's.

use crate::common;
use crate::e2e_copy_903::rows;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn an_empty_regex_match_keeps_the_character_it_steps_over() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = common::ChildGuard(child);
    for (sql, want) in [
        ("SELECT regexp_replace('abc', 'x*', '-', 'g')", "-a-b-c-"),
        ("SELECT regexp_replace('abc', '', '-', 'g')", "-a-b-c-"),
        ("SELECT regexp_replace('abc', '^', '>', 'g')", ">abc"),
        ("SELECT regexp_replace('abc', '$', '<', 'g')", "abc<"),
        ("SELECT regexp_replace('abc', 'b*', '-', 'g')", "-a--c-"),
        ("SELECT regexp_replace('baaac', 'a*', '-', 'g')", "-b--c-"),
        ("SELECT regexp_replace('abc', '(?=b)', '-', 'g')", "a-bc"),
        (
            "SELECT regexp_replace('ab cd', '\\y', '|', 'g')",
            "|ab| |cd|",
        ),
        ("SELECT regexp_replace('aaa', 'a*?', '-', 'g')", "-a-a-a-"),
        ("SELECT regexp_replace('abc', 'x*', '-', 1, 2)", "a-bc"),
        ("SELECT regexp_replace('abc', 'x*', '-', 2, 0)", "a-b-c-"),
        ("SELECT regexp_replace('abc', 'x*', '-', 2, 3)", "abc-"),
        ("SELECT regexp_replace('abc', 'x*', '-', 4, 0)", "abc-"),
        ("SELECT regexp_split_to_array('abc', 'x*')", "{a,b,c}"),
        ("SELECT regexp_split_to_array('abc', 'b*')", "{a,c}"),
        ("SELECT regexp_split_to_array('baaac', 'a*')", "{b,c}"),
        ("SELECT regexp_split_to_array('abc', '^')", "{abc}"),
        ("SELECT regexp_split_to_array('abc', '$')", "{abc}"),
        ("SELECT regexp_split_to_array('abc', '(?=b)')", "{a,bc}"),
        ("SELECT regexp_split_to_array('a b  c', '\\s*')", "{a,b,c}"),
        (
            "SELECT regexp_split_to_array('aXbXc', 'X*?')",
            "{a,X,b,X,c}",
        ),
        (
            "SELECT regexp_split_to_array('ab cd', '\\y')",
            "{ab,\" \",cd}",
        ),
        ("SELECT regexp_split_to_array('', 'x*')", "{\"\"}"),
        ("SELECT regexp_split_to_table('baaac', 'a*')", "b\nc"),
        (
            "SELECT regexp_matches('baaac', 'a*', 'g')",
            "{\"\"}\n{aaa}\n{\"\"}\n{\"\"}",
        ),
        (
            "SELECT regexp_count('baaac', 'a*'), regexp_count('abc', 'x*', 5)",
            "4|0",
        ),
        (
            "SELECT regexp_instr('baaac', 'a*', 1, 2), regexp_instr('baaac', 'a*', 1, 3), \
             regexp_instr('baaac', 'a*', 1, 4), regexp_instr('abc', 'x*', 4)",
            "2|5|6|4",
        ),
        ("SELECT regexp_substr('baaac', 'a*', 1, 2)", "aaa"),
    ] {
        let mut got = rows(&mut s, sql);
        got.truncate(got.trim_end_matches('\n').len());
        assert_eq!(got, want, "{sql}");
    }
}

#[test]
fn regexp_split_to_table_expands_in_a_mixed_select_list() {
    let (child, mut s) = crate::e2e_from_item_describe_wire_v7410::server();
    let _child = common::ChildGuard(child);
    for (sql, want) in [
        (
            "SELECT piece FROM regexp_split_to_table('a,b', ',') AS t(piece)",
            "a\nb\n",
        ),
        (
            "SELECT regexp_split_to_table('a,b', ',') AS piece",
            "a\nb\n",
        ),
        (
            "SELECT generate_series(1,2) AS n, regexp_split_to_table('a,b', ',') AS piece",
            "1|a\n2|b\n",
        ),
        (
            "SELECT generate_series(1,2) AS n, regexp_split_to_table(NULL::text, ',') AS piece",
            "1|\n2|\n",
        ),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
}

#[test]
fn regexp_split_to_table_names_itself_in_flag_errors() {
    use crate::e2e_error_position_900::{refused, run};

    let (child, mut s) = crate::e2e_from_item_describe_wire_v7410::server();
    let _child = common::ChildGuard(child);
    for sql in [
        "SELECT regexp_split_to_table('a,b', ',', 'g')",
        "SELECT * FROM regexp_split_to_table('a,b', ',', 'g')",
        "SELECT * FROM ROWS FROM (regexp_split_to_table('a,b', ',', 'g'), unnest(ARRAY[1,2]))",
        "SELECT generate_series(1,2), regexp_split_to_table('a,b', ',', 'g')",
    ] {
        let (code, message, _) = refused(&mut s, sql);
        assert_eq!(code, "22023", "{sql}");
        assert_eq!(
            message, "regexp_split_to_table() does not support the \"global\" option",
            "{sql}"
        );
    }
    run(&mut s, "CREATE TABLE empty_split (s text)");
    let sql = "SELECT regexp_split_to_table(s, ',', 'g') FROM empty_split";
    assert_eq!(rows(&mut s, sql), "");
}
