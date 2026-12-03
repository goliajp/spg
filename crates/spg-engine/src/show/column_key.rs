//! What MySQL's DESCRIBE and the result metadata say of a column's keys. The
//! primary key is the PRIMARY KEY or, of a table without one, the first
//! unique key over whole NOT NULL columns; another column is shown by the
//! first key it leads, in the order SHOW INDEX lists them.

use alloc::vec::Vec;

use spg_storage::{Catalog, Table};

use crate::system_catalog::{CatalogIndex, mysql_is_primary};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Leads {
    #[default]
    None,
    Primary,
    /// a unique key of this column alone
    Unique,
    Multiple,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct ColumnKey {
    pub(crate) leads: Leads,
    /// whether any key has the column
    pub(crate) part: bool,
}

impl ColumnKey {
    pub(crate) fn shown(self) -> &'static str {
        match self.leads {
            Leads::None => "",
            Leads::Primary => "PRI",
            Leads::Unique => "UNI",
            Leads::Multiple => "MUL",
        }
    }
}

/// The keys of each column of `t`.
pub(crate) fn column_keys(cat: &Catalog, t: &Table) -> Vec<ColumnKey> {
    let cols = &t.schema().columns;
    let mut out = alloc::vec![ColumnKey::default(); cols.len()];
    if t.indices().is_empty() && t.schema().uniqueness_constraints.is_empty() {
        return out;
    }
    let keys = super::key_order::shown_order(cat, t);
    let not_null = |p: &usize| cols.get(*p).is_some_and(|c| !c.nullable);
    let primary = keys.iter().position(mysql_is_primary).or_else(|| {
        keys.iter().position(|k| {
            k.is_unique
                && k.expression.is_none()
                && !k.columns.is_empty()
                && k.columns.iter().all(not_null)
                && !super::key_order::has_prefix(t, k)
        })
    });
    if let Some(k) = primary {
        for &p in &keys[k].columns {
            out[p].leads = Leads::Primary;
        }
    }
    // a functional key is over a hidden column of its own, not these
    let functional =
        |k: &&CatalogIndex| k.expression.is_some() && !super::key_order::has_prefix(t, k);
    for k in keys.iter().filter(|k| !functional(k)) {
        for (i, &p) in k.columns.iter().enumerate() {
            let Some(c) = out.get_mut(p) else { continue };
            c.part = true;
            if i == 0 && c.leads == Leads::None {
                c.leads = if k.is_unique && k.columns.len() == 1 {
                    Leads::Unique
                } else {
                    Leads::Multiple
                };
            }
        }
    }
    out
}
