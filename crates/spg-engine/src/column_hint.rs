//! The HINT PostgreSQL 18.6 attaches to a column that does not exist:
//! `Perhaps you meant to reference the column "lj.name".`
//!
//! A candidate is any column of a FROM item, scored by edit distance from
//! the name written. It qualifies when fewer than half the written name's
//! bytes would change; a qualified reference adds the distance from its
//! qualifier to the item's name. The lowest score at most 3 wins, two
//! equal ones are both named, and three or more name none.

use alloc::string::String;
use alloc::vec::Vec;

use crate::EngineError;
use crate::derived_qualifiers::Source;

const MAX_DISTANCE: usize = 3;

impl EngineError {
    /// The error without its hint, for a caller that decides by its kind
    /// (a subquery probe reading a missing column as an outer reference).
    pub(crate) fn unhinted(&self) -> &EngineError {
        match self {
            EngineError::Hinted { inner, .. } => inner,
            e => e,
        }
    }
}

/// `e`, the error for the reference `c`, with the hint when there is one.
pub(crate) fn hinted(
    e: EngineError,
    sources: &[(String, Source<'_>)],
    c: &spg_sql::ast::ColumnName,
) -> EngineError {
    match shadowed(sources, c).or_else(|| hint(sources, c.qualifier.as_deref(), &c.name)) {
        Some(hint) => EngineError::Hinted {
            hint,
            inner: alloc::boxed::Box::new(e),
        },
        None => e,
    }
}

fn hint(sources: &[(String, Source<'_>)], qualifier: Option<&str>, name: &str) -> Option<String> {
    let mut best = MAX_DISTANCE + 1;
    let mut found: Vec<(&str, &str)> = Vec::new();
    let mut crowded = false;
    for (i, (alias, src)) in sources.iter().enumerate() {
        let alias = spg_sql::namespace::bare_of(alias);
        // a DML statement's `old` and `new` are its target again
        if i > 0 && matches!(alias, "old" | "new") && same_table(src, &sources[0].1) {
            continue;
        }
        let penalty = qualifier.map_or(0, |q| distance(q, alias));
        for col in columns(src) {
            let d = distance(name, col);
            if d > name.len() / 2 || d + penalty > best.min(MAX_DISTANCE) {
                continue;
            }
            if d + penalty < best {
                best = d + penalty;
                found.clear();
                crowded = false;
            }
            // the same column reached twice (a correlated scope) is one
            if found.contains(&(alias, col)) {
                continue;
            }
            if found.len() == 2 {
                crowded = true;
            } else if !crowded {
                found.push((alias, col));
            }
        }
    }
    if crowded {
        return None;
    }
    let shown = |(a, c): (&str, &str)| alloc::format!("the column \"{a}.{c}\"");
    let mut it = found.into_iter().map(shown);
    let first = it.next()?;
    Some(match it.next() {
        Some(second) => {
            alloc::format!("HINT:  Perhaps you meant to reference {first} or {second}.")
        }
        None => alloc::format!("HINT:  Perhaps you meant to reference {first}."),
    })
}

/// A qualified name an outer item of the same name has, which the
/// nearer item hides: PostgreSQL says so instead of guessing.
fn shadowed(sources: &[(String, Source<'_>)], c: &spg_sql::ast::ColumnName) -> Option<String> {
    let q = c.qualifier.as_deref()?;
    let mut named = sources
        .iter()
        .filter(|(a, _)| crate::ambiguity::labels(a, q))
        .skip(1);
    named
        .any(|(_, t)| columns(t).contains(&c.name.as_str()))
        .then(|| {
            alloc::format!(
                "DETAIL:  There is a column named \"{}\" in table \"{}\", but it cannot be \
             referenced from this part of the query.",
                c.name,
                spg_sql::namespace::bare_of(q)
            )
        })
}

pub(crate) fn same_table(a: &Source<'_>, b: &Source<'_>) -> bool {
    matches!((a, b), (Source::Table(x), Source::Table(y)) if core::ptr::eq(*x, *y))
}

fn columns<'a>(src: &'a Source<'_>) -> Vec<&'a str> {
    match src {
        Source::Table(t) => t.schema().columns.iter().map(|c| c.name.as_str()).collect(),
        Source::Derived(names) => names.iter().map(String::as_str).collect(),
    }
}

/// Levenshtein distance over characters, unit costs.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diag = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let next = (diag + usize::from(ca != *cb))
                .min(row[j] + 1)
                .min(row[j + 1] + 1);
            diag = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}
