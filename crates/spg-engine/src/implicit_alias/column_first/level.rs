//! The FROM items a bare name may read, level by level, and which of them
//! it does read.

use alloc::string::String;
use alloc::vec::Vec;
use core::cell::Cell;

use spg_sql::ast::{ColumnName, FromClause};
use spg_sql::namespace::bare_of;

use super::super::refused::{AMBIGUOUS_COLUMN, INVALID_REFERENCE, LATER_REFERENCE, UNSEEN_COLUMN};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Stored,
    /// A subquery, a view or a WITH query.
    Query,
    Function,
}

pub(super) struct Item {
    /// What its columns are qualified by.
    pub(super) qualifier: String,
    /// What a whole-row reference names it by.
    pub(super) name: String,
    pub(super) kind: Kind,
    pub(super) columns: Option<Vec<String>>,
    /// The columns it shares with the items before it (`JOIN … USING`),
    /// which the first of them gives.
    pub(super) merged: Vec<String>,
    /// Such a column is of either side (a RIGHT or FULL join's).
    pub(super) either: bool,
    /// Its columns are named whatever their case, as in MySQL.
    pub(super) fold: bool,
    /// It hides the outer item a name in its query reads.
    pub(super) in_the_way: Cell<bool>,
}

impl Item {
    pub(super) fn has(&self, column: &str) -> bool {
        let same = |c: &String| c == column || self.fold && c.eq_ignore_ascii_case(column);
        (self.columns.as_ref()).is_some_and(|cols| cols.iter().any(same))
            || self.kind == Kind::Stored && !self.fold && crate::select::is_system_column(column)
    }
}

/// How a bare name is to be written.
pub(super) enum Read<'a> {
    AsWritten,
    Qualified(&'a str),
    /// The row of the item it names.
    Row,
    /// Refused, by the qualifier that says why.
    Refused(String),
}

#[derive(Clone, Copy)]
pub(super) struct Level<'a> {
    pub(super) items: &'a [Item],
    /// Items of the query the name may not read, where the executor would:
    /// those after a JOIN's ON, or set apart from it by a comma.
    pub(super) unseen: [&'a [Item]; 2],
    /// The output columns the clause also reads, once no item has one.
    pub(super) outputs: &'a [String],
    /// What an UPDATE or DELETE joins its target to, whose derived tables do
    /// not see the target.
    pub(super) sources: Option<&'a FromClause>,
    /// The target the level's items are joined to, a name of both ambiguous.
    pub(super) target: Option<&'a Item>,
    pub(super) up: Option<&'a Level<'a>>,
}

impl<'a> Level<'a> {
    pub(super) fn of(items: &'a [Item], up: Option<&'a Level<'a>>) -> Self {
        Self {
            items,
            unseen: [&[]; 2],
            outputs: &[],
            sources: None,
            target: None,
            up,
        }
    }

    fn unseen(&self) -> impl Iterator<Item = &'a Item> + use<'a> {
        self.unseen.into_iter().flatten()
    }

    /// The items of the level and of those around it.
    pub(super) fn around(&'a self) -> impl Iterator<Item = &'a Item> {
        core::iter::successors(Some(self), |l| l.up).flat_map(|l| l.items)
    }

    /// What `c` reads, where some level has an item named as `c` is, or one
    /// out of sight has such a column, that would be read for it.
    pub(super) fn read(&'a self, c: &ColumnName) -> Read<'a> {
        let named = |i: &Item| i.name.eq_ignore_ascii_case(&c.name);
        let mut passed: Vec<&Item> = Vec::new();
        let mut taken = false;
        let mut at = Some(self);
        while let Some(l) = at {
            taken |= l.unseen().any(|i| i.has(&c.name) || named(i));
            let mut holders = l.items.iter().filter(|i| i.has(&c.name));
            let Some(item) = holders.next() else {
                if l.items.iter().any(|i| i.columns.is_none()) || l.outputs.contains(&c.name) {
                    return Read::AsWritten;
                }
                passed.extend(l.items.iter().chain(l.unseen()));
                at = l.up;
                continue;
            };
            let target = l.target.into_iter().filter(|i| i.has(&c.name));
            let rest: Vec<&Item> = holders.chain(target).collect();
            if rest.iter().any(|i| !i.merged.contains(&c.name)) {
                // where no item has the name it is refused as any other is
                return if passed.iter().any(|i| named(i)) {
                    Read::Refused(alloc::format!("{AMBIGUOUS_COLUMN}{}", c.name))
                } else {
                    Read::AsWritten
                };
            }
            if rest.iter().any(|i| i.either) {
                return Read::AsWritten;
            }
            let mut clashes = (passed.iter().copied())
                .chain(l.around())
                .chain(l.unseen())
                .filter(|i| named(i));
            let written = match item.kind {
                _ if taken => true,
                _ if !core::ptr::eq(l, self) => clashes.next().is_some(),
                // found before any row of the level is
                Kind::Stored => false,
                Kind::Query => clashes.next().is_some(),
                Kind::Function => clashes.any(|i| !core::ptr::eq(i, item)),
            };
            if !written {
                return Read::AsWritten;
            }
            let reached = bare_of(&item.qualifier);
            let mut hidden = false;
            for i in (passed.iter()).filter(|i| i.name.eq_ignore_ascii_case(reached)) {
                i.in_the_way.set(true);
                hidden = true;
            }
            return if hidden {
                Read::AsWritten
            } else {
                Read::Qualified(&item.qualifier)
            };
        }
        if !taken {
            return Read::AsWritten;
        }
        if self.around().any(named) {
            let _ = self.out_of_sight(&c.name);
            return Read::Row;
        }
        let apart = core::iter::successors(Some(self), |l| l.up)
            .flat_map(|l| l.unseen[0])
            .find(|i| i.has(&c.name));
        let table = apart.map_or("", |i| i.name.as_str());
        Read::Refused(alloc::format!(
            "{UNSEEN_COLUMN}{}{UNSEEN_COLUMN}{table}",
            c.name
        ))
    }

    /// The qualifier that refuses `q`, when it names an item its place does
    /// not see and none that it does; one in the way of an outer item is
    /// marked.
    pub(super) fn out_of_sight(&'a self, q: &str) -> Option<String> {
        let name = bare_of(q);
        let levels = || core::iter::successors(Some(self), |l| l.up);
        let named = |i: &Item| i.name == name;
        for l in levels() {
            if l.items.iter().any(named) {
                return None;
            }
            let around = l.up.is_some_and(|u| u.around().any(named));
            for i in l.unseen().filter(|i| around && named(i)) {
                i.in_the_way.set(true);
            }
        }
        let in_part = |n: usize| levels().any(|l| l.unseen[n].iter().any(named));
        let mark = match (in_part(0), in_part(1)) {
            (true, _) => INVALID_REFERENCE,
            (_, true) => LATER_REFERENCE,
            _ => return None,
        };
        Some(alloc::format!("{mark}{name}"))
    }

    /// Whether an item is named as `c` is and no level has such a column.
    pub(super) fn is_row(&'a self, c: &ColumnName) -> bool {
        self.around().any(|i| i.name == c.name)
            && !(self.around()).any(|i| i.columns.is_none() || i.has(&c.name))
    }
}
