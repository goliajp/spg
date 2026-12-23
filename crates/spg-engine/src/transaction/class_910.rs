//! What release 9.1.0 recorded for a statement of a transaction, for the
//! replay of a log it wrote.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Cte, CteBody, Statement};

use crate::Engine;

/// The tables release 9.1.0 recorded for a statement: the target of an
/// INSERT, UPDATE or DELETE and of its CTEs of those kinds, as written. It
/// recorded none for MERGE, for a statement with a MERGE in a CTE, or for
/// EXPLAIN, so its COMMIT checked no deferred constraint of their tables.
/// Empty outside the replay of a log of a release before 9.2.0.
pub(crate) fn names(stmt: &Statement) -> Vec<String> {
    if !crate::replay_mode::older_release() {
        return Vec::new();
    }
    let (own, ctes): (Option<&String>, &[Cte]) = match stmt {
        Statement::Insert(i) => (Some(&i.table), &i.ctes),
        Statement::Update(u) => (Some(&u.table), &u.ctes),
        Statement::Delete(d) => (Some(&d.table), &d.ctes),
        Statement::Select(s) => (None, &s.ctes),
        _ => return Vec::new(),
    };
    let mut names: Vec<String> = own.into_iter().cloned().collect();
    for c in ctes {
        match &c.body {
            CteBody::Select(_) => {}
            CteBody::Insert(i) => names.push(i.table.clone()),
            CteBody::Update(u) => names.push(u.table.clone()),
            CteBody::Delete(d) => names.push(d.table.clone()),
            CteBody::Merge(_) => return Vec::new(),
        }
    }
    names
}

impl Engine {
    /// Keeps [`names`] of a statement that succeeded with its transaction.
    pub(crate) fn record_names_910(&mut self, names: Vec<String>) {
        let st = (self.current_tx).and_then(|tx| self.tx_catalogs.get_mut(&tx));
        if let Some(st) = st {
            st.stmt_names.extend(names);
        }
    }
}
