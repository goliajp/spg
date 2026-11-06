//! 9.2.0 — the empty tsquery, as PostgreSQL 18.6 makes it: a query whose
//! words are all stopwords is empty (it matches nothing and prints as an
//! empty string) and comes with a NOTICE, and text with no word at all
//! gives the other NOTICE PostgreSQL gives. SPG kept the stopwords as
//! terms (`to_tsquery('english', 'the')` was `'the'`), raised no notice,
//! and refused `''::tsquery`. A word of 2047 bytes or more is not indexed
//! (a NOTICE each) and a lexeme keeps 255 positions, 256 when written.

use crate::e2e_collations_920::notices;
use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::unique_dir;

const ONLY_STOPWORDS: &str =
    "text-search query contains only stop words or doesn't contain lexemes, ignored";

#[test]
fn a_query_of_stopwords_is_empty_and_says_so() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in [
        (
            "SELECT to_tsquery('english', 'the & a'), plainto_tsquery('english', 'the a'), \
             phraseto_tsquery('english', 'the of'), websearch_to_tsquery('english', 'the')",
            "|||",
        ),
        (
            "SELECT to_tsquery('english', 'the & dogs'), to_tsquery('english', 'the | dogs'), \
             to_tsquery('english', '!the')",
            "'dog'|'dog'|",
        ),
        (
            "SELECT numnode(to_tsquery('english', 'the')), \
             to_tsquery('english', 'the')::text = '', \
             querytree(to_tsquery('english', 'the')), \
             to_tsvector('english', 'the dogs') @@ to_tsquery('english', 'the')",
            "0|t||f",
        ),
        ("SELECT ''::tsquery::text = ''", "t"),
        // an empty side of a combination leaves the other
        (
            "SELECT ''::tsquery || 'b'::tsquery, 'b'::tsquery || ''::tsquery, \
             ''::tsquery && 'b'::tsquery, !! ''::tsquery, ''::tsquery <-> 'b'::tsquery, \
             tsquery_phrase(''::tsquery, 'b'::tsquery, 2), ''::tsquery || ''::tsquery",
            "'b'|'b'|'b'||'b'|'b'|",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    let only = (String::from(ONLY_STOPWORDS), String::new());
    assert_eq!(
        notices(&mut s, "SELECT to_tsquery('english', 'the')"),
        vec![only.clone()]
    );
    assert_eq!(
        notices(
            &mut s,
            "SELECT plainto_tsquery('english', 'the a'), websearch_to_tsquery('english', 'the')"
        ),
        [only.clone(), only]
    );
    let none = (
        String::from("text-search query doesn't contain lexemes: \"\""),
        String::new(),
    );
    for sql in [
        "SELECT to_tsquery('simple', '')",
        "SELECT plainto_tsquery('english', '')",
        "SELECT ''::tsquery",
        "SELECT CAST('' AS tsquery)",
    ] {
        assert_eq!(notices(&mut s, sql), vec![none.clone()], "{sql}");
    }
    assert_eq!(
        notices(&mut s, "SELECT 'cats & dogs'::tsquery"),
        Vec::<(String, String)>::new()
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_word_too_long_is_not_indexed_and_a_lexeme_keeps_its_first_positions() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in [
        (
            "SELECT array_length(regexp_split_to_array(split_part( \
             to_tsvector('simple', repeat('a ', 300))::text, ':', 2), ','), 1)",
            "255",
        ),
        (
            "SELECT length(to_tsvector('simple', repeat('y', 2046) || ' ok'))",
            "2",
        ),
        (
            "SELECT right(('a:5 a:' || array_to_string(array(SELECT g::text \
             FROM generate_series(300, 1, -1) g), ','))::tsvector::text, 12)",
            ",254,255,256",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    let too_long = (
        String::from("word is too long to be indexed"),
        String::from("Words longer than 2047 characters are ignored."),
    );
    for (sql, raised) in [
        (
            "SELECT to_tsvector('simple', repeat('y', 2047) || ' ok')",
            1,
        ),
        (
            "SELECT to_tsvector('simple', repeat('é', 1100) || ' ok')",
            1,
        ),
        (
            "SELECT to_tsvector('simple', repeat('y', 2100) || ' ok ' || repeat('z', 2100))",
            2,
        ),
        (
            "SELECT jsonb_to_tsvector('simple', jsonb_build_object('a', repeat('y', 2100) || ' ok'), \
             '\"string\"')",
            1,
        ),
    ] {
        assert_eq!(
            notices(&mut s, sql),
            vec![too_long.clone(); raised],
            "{sql}"
        );
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT to_tsvector('simple', repeat('y', 2047) || ' ok')::text"
        ),
        "'ok':1"
    );
    assert_eq!(
        err(&mut s, "SELECT repeat('w', 2047)::tsvector"),
        "54000 word is too long (2047 bytes, max 2046 bytes)"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
