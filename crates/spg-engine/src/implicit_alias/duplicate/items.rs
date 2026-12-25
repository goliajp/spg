//! The name a FROM item is reached by, and when two of one level conflict.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::TableRef;
use spg_storage::shown_relname;

use super::super::written;
use super::{Found, Item, Walk};

impl Walk<'_> {
    pub(super) fn item(&self, t: &TableRef) -> Option<Item> {
        let name = match &t.alias {
            // a catalog relation keeps the name it was written by as its alias
            Some(a) if t.alias_is_written_name => {
                let relation = Some(t.name.clone());
                return Some(Item {
                    name: a.clone(),
                    relation,
                });
            }
            Some(a) => a.clone(),
            None if t.names_a_relation() => {
                let relation = (!self.is_cte(t)).then(|| written(&t.name, t.qualified));
                let name = String::from(shown_relname(&t.name));
                return Some(Item { name, relation });
            }
            // a subquery or VALUES list without an alias has no name
            None if t.lateral_subquery.is_some() => return None,
            None => match &t.rows_from {
                Some(calls) => calls.first().map(|(f, _)| f.clone())?,
                None => t.name.clone(),
            },
        };
        // names the parser makes up for its own rewrites are never written
        (!name.starts_with("__spg_")).then_some(Item {
            name,
            relation: None,
        })
    }

    pub(super) fn add(&mut self, level: &mut Vec<Item>, item: Item) -> Found {
        for seen in level.iter() {
            if self.conflict(seen, &item) {
                return Err(item.name);
            }
        }
        level.push(item);
        Ok(())
    }

    /// Two items of one name conflict unless both are unaliased relations
    /// and different ones.
    pub(super) fn conflict(&mut self, a: &Item, b: &Item) -> bool {
        if self.skips_names || a.name != b.name {
            return false;
        }
        match (&a.relation, &b.relation) {
            // two relations of one name are compared only once each was
            // found: a name the search path does not reach is refused first
            (Some(_), Some(_)) if self.missing.is_some() => true,
            (Some(x), Some(y)) if x != y => {
                let same = self.scopes.same_relation(x, y) == Some(true);
                self.read_apart |= !same;
                same
            }
            _ => true,
        }
    }
}

/// A relation name the parser made up for one of its rewrites, not a
/// catalog relation it renamed.
pub(super) fn made_up(t: &TableRef) -> bool {
    t.name.starts_with("__spg_") && !t.alias_is_written_name
}
