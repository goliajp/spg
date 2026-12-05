//! 9.2.0 — the excerpt `ts_headline` picks without `MaxFragments`, as
//! PostgreSQL 18.6 picks it.
//!
//! The excerpt grows past `MinWords` until it can end on a word longer than
//! `ShortWord` (or a query match), up to `MaxWords`; a cover longer than
//! `MaxWords` is cut back off short words; the excerpt with the most query
//! matches wins, then one with a good end; separators at the edges stay.
//! The old selector stopped at exactly `MinWords` words from the first
//! match. Expected values are PostgreSQL 18.6's for the same statements.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

const FOX: &str = "a b c d e f fox g h i j k l m n o p";
const CAT: &str =
    "The fat cat sat on the mat. The dog chased the cat around the house all day long.";

#[test]
fn ts_headline_picks_its_excerpt_as_postgres_does() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (doc, query, opts, out) in [
        (FOX, "fox", "MaxWords=5, MinWords=2", "<b>fox</b> g h i j"),
        (FOX, "fox", "MaxWords=5, MinWords=1", "<b>fox</b>"),
        (
            FOX,
            "fox",
            "MaxWords=7, MinWords=3",
            "<b>fox</b> g h i j k l",
        ),
        (
            FOX,
            "fox",
            "MaxWords=5, MinWords=2, ShortWord=0",
            "<b>fox</b> g",
        ),
        (
            "a b c d e f g h i j fox",
            "fox",
            "MaxWords=5, MinWords=2",
            "g h i j <b>fox</b>",
        ),
        (
            "alpha beta gamma delta epsilon fox zeta eta theta iota kappa lambda",
            "fox",
            "MaxWords=4, MinWords=2, ShortWord=5",
            "<b>fox</b> zeta eta theta",
        ),
        (CAT, "cat", "MaxWords=5, MinWords=2", "<b>cat</b> around"),
        (
            CAT,
            "cat & dog",
            "MaxWords=5, MinWords=2",
            "<b>dog</b> chased the <b>cat</b>",
        ),
        (
            CAT,
            "cat",
            "MaxWords=35, MinWords=15",
            "<b>cat</b> sat on the mat. The dog chased the <b>cat</b> around the house all day long",
        ),
        // a cover longer than MaxWords is cut back off its short words
        (
            "fox a b c d e dog",
            "fox & dog",
            "MaxWords=5, MinWords=4",
            "<b>fox</b> a b c ",
        ),
        (
            "fox alpha bb gamma dd epsilon dog",
            "fox & dog",
            "MaxWords=5, MinWords=2",
            "<b>fox</b> alpha bb gamma",
        ),
        (
            "a b c fox.",
            "fox",
            "MaxWords=10, MinWords=8",
            "a b c <b>fox</b>.",
        ),
        (
            "The quick brown fox",
            "fox",
            "MaxWords=4, MinWords=3",
            "quick brown <b>fox</b>",
        ),
        (
            "fox fox fox a b c d e",
            "fox",
            "MaxWords=4, MinWords=2",
            "<b>fox</b> <b>fox</b>",
        ),
        (
            "fox a b c d alpha fox fox",
            "fox",
            "MaxWords=4, MinWords=3",
            "alpha <b>fox</b> <b>fox</b>",
        ),
        (
            "fox and zebra here then dog and more fox then dog",
            "fox & dog",
            "MaxWords=8, MinWords=2",
            "<b>fox</b> and zebra here then <b>dog</b>",
        ),
        (
            "cat one two three fox and later dog",
            "fox | dog",
            "MaxWords=8, MinWords=2",
            "<b>fox</b> and later",
        ),
        // no cover: the first MinWords words
        (
            "cat one two three fox and later dog",
            "fox & !dog",
            "MaxWords=8, MinWords=2",
            "cat one",
        ),
        (
            "fox jumped, dog barked",
            "fox <-> dog",
            "MaxWords=5, MinWords=1",
            "<b>fox</b>",
        ),
        (
            "fat rat ran and the fat cat sat on the mat",
            "fat <-> cat",
            "MaxWords=8, MinWords=2",
            "<b>fat</b> <b>cat</b>",
        ),
        (
            "  no match, here at all. ",
            "zebra",
            "MaxWords=4, MinWords=2",
            "  no match",
        ),
        (
            "The quick brown fox jumps over the lazy dog",
            "fox",
            "StartSel=[, StopSel=], MaxWords=8, MinWords=4",
            "[fox] jumps over the lazy",
        ),
    ] {
        let sql = format!(
            "SELECT ts_headline('english', '{doc}', to_tsquery('english', '{query}'), '{opts}')"
        );
        assert_eq!(ok(&mut s, &sql), [out], "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
