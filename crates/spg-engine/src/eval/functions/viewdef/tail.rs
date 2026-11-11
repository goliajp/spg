//! What follows ORDER BY in a view's definition: the row count and the row
//! locks, each on a line of its own one space in.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{LockStrength, LockWait, SelectStatement};

/// `OFFSET` then `LIMIT` (or `FETCH FIRST … WITH TIES`), each on a line of
/// its own one space in, as PostgreSQL 18.6 lays them out after ORDER BY.
pub(super) fn row_count_text(stmt: &SelectStatement) -> String {
    let mut out = String::new();
    if let Some(o) = &stmt.offset {
        out.push_str(&alloc::format!("\n OFFSET {o}"));
    }
    match &stmt.limit {
        Some(n) if stmt.limit_with_ties => {
            out.push_str(&alloc::format!("\n FETCH FIRST ({n}) ROWS WITH TIES"));
        }
        Some(n) => out.push_str(&alloc::format!("\n LIMIT {n}")),
        None => {}
    }
    out
}

/// ` FOR UPDATE OF t`, a line per relation: PostgreSQL 18.6 names every
/// relation the FROM brings when the statement named none.
pub(super) fn locking_text(stmt: &SelectStatement) -> String {
    let Some(l) = &stmt.locking else {
        return String::new();
    };
    let strength = match l.strength {
        LockStrength::Update => "UPDATE",
        LockStrength::NoKeyUpdate => "NO KEY UPDATE",
        LockStrength::Share => "SHARE",
        LockStrength::KeyShare => "KEY SHARE",
    };
    let named = |t: &spg_sql::ast::TableRef| t.alias.clone().unwrap_or_else(|| t.name.clone());
    let tables: Vec<String> = if l.of_tables.is_empty() {
        let from = stmt.from.iter();
        from.flat_map(|f| {
            core::iter::once(named(&f.primary)).chain(f.joins.iter().map(|j| named(&j.table)))
        })
        .collect()
    } else {
        l.of_tables.clone()
    };
    let wait = match l.policy {
        LockWait::Wait => "",
        LockWait::NoWait => " NOWAIT",
        LockWait::SkipLocked => " SKIP LOCKED",
    };
    // one line per relation
    let mut out = String::new();
    for t in &tables {
        let t = spg_sql::keywords::quote(t);
        out.push_str(&alloc::format!("\n FOR {strength} OF {t}{wait}"));
    }
    out
}
