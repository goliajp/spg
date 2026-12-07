//! How a statement writes each table it names.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CteBody, OnConflictAction, Statement};

pub(super) const INSERTS: u8 = 1;
pub(super) const UPDATES: u8 = 2;
/// An UPDATE that assigns a column its default.
pub(super) const DEFAULTS: u8 = 8;
pub(super) const DELETES: u8 = 4;

/// Whether `stmt` only inserts into each of `tables`: no update, delete
/// or upsert of any of them, in itself or in a data-modifying CTE.
pub(super) fn inserts_only(stmt: &Statement, tables: &[String]) -> bool {
    let kinds = write_kinds(stmt);
    tables.iter().all(|t| {
        let kind = (kinds.iter().filter(|(name, _)| name == t)).fold(0, |acc, (_, k)| acc | k);
        kind == INSERTS
    })
}

/// The tables `stmt` writes and how: its own target and those of its
/// data-modifying CTEs. `ON CONFLICT DO UPDATE` inserts and updates.
pub(super) fn write_kinds(stmt: &Statement) -> Vec<(String, u8)> {
    let mut out = Vec::new();
    let ctes = match stmt {
        Statement::Select(s) => &s.ctes,
        Statement::Insert(i) => {
            out.push((i.table.clone(), insert_kind(i)));
            &i.ctes
        }
        Statement::Update(u) => {
            out.push((u.table.clone(), update_kind(u)));
            &u.ctes
        }
        Statement::Delete(d) => {
            out.push((d.table.clone(), DELETES));
            &d.ctes
        }
        _ => return out,
    };
    for c in ctes {
        match &c.body {
            CteBody::Insert(i) => out.push((i.table.clone(), insert_kind(i))),
            CteBody::Update(u) => out.push((u.table.clone(), update_kind(u))),
            CteBody::Delete(d) => out.push((d.table.clone(), DELETES)),
            CteBody::Select(_) | CteBody::Merge(_) => {}
        }
    }
    out
}

fn update_kind(u: &spg_sql::ast::UpdateStatement) -> u8 {
    if (u.assignments.iter()).any(|(_, e)| crate::dml::is_column_default_marker(e)) {
        return UPDATES | DEFAULTS;
    }
    UPDATES
}

fn insert_kind(i: &spg_sql::ast::InsertStatement) -> u8 {
    match i.on_conflict.as_ref().map(|oc| &oc.action) {
        Some(OnConflictAction::Update { .. }) => INSERTS | UPDATES,
        _ => INSERTS,
    }
}
