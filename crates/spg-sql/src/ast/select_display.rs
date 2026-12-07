//! The SQL spelling of a SELECT arm, before its set operations and final tail.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use super::SelectStatement;

pub(super) fn write_bare_select(s: &SelectStatement, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str("SELECT ")?;
    // DISTINCT ON keeps its keys: a view is stored as this text
    if let [first, rest @ ..] = s.distinct_on.as_slice() {
        write!(f, "DISTINCT ON ({first}")?;
        rest.iter().try_for_each(|e| write!(f, ", {e}"))?;
        f.write_str(") ")?;
    } else if s.distinct {
        f.write_str("DISTINCT ")?;
    }
    write_select_body(s, f)
}

fn write_select_body(s: &SelectStatement, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    for (i, item) in s.items.iter().enumerate() {
        if i > 0 {
            f.write_str(", ")?;
        }
        write!(f, "{item}")?;
    }
    let (sample, filter) = s.written_filters();
    if let Some(t) = &s.from {
        write!(f, " FROM {t}")?;
        if let Some(sample) = sample {
            write!(f, " {sample}")?;
        }
    }
    if let Some(e) = filter {
        write!(f, " WHERE {e}")?;
    }
    if let Some(gs) = &s.group_by {
        let keys: Vec<String> = gs.iter().map(|g| format!("{g}")).collect();
        let keys = keys.join(", ");
        let keys: &str = if keys.is_empty() { "()" } else { &keys };
        write!(f, " GROUP BY {keys}")?;
    } else if s.group_by_all {
        // v7.30.1 (mailrs round-24 class audit) — the GROUP BY ALL shortcut parses to group_by:
        // None + this flag; dropping it turned an aggregate query into a bare projection on
        // re-parse.
        f.write_str(" GROUP BY ALL")?;
    }
    if let Some(h) = &s.having {
        write!(f, " HAVING {h}")?;
    }
    Ok(())
}
