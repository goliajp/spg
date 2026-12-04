//! Where PostgreSQL points a COLLATE on a type that takes none: at the
//! COLLATE, except in a CREATE TYPE's field list and a CREATE INDEX's key,
//! which it refuses with no position.

use super::PG;

pub(super) fn position(sql: &str) -> Option<usize> {
    let mut words = spg_sql::tx_control::statement_text(sql).split_ascii_whitespace();
    let create_type = words
        .next()
        .is_some_and(|w| w.eq_ignore_ascii_case("create"))
        && words.next().is_some_and(|w| {
            ["type", "index", "unique"]
                .iter()
                .any(|k| w.eq_ignore_ascii_case(k))
        });
    if create_type {
        return None;
    }
    spg_sql::element_position::word_position(sql, PG, "collate")
}
