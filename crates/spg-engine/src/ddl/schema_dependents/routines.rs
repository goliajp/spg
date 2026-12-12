//! What depends on a schema's objects through routines, for `DROP SCHEMA`:
//! a routine outside whose SQL-standard body calls a function or reads a
//! relation the schema holds, a function outside reached through a type
//! the schema holds, and what depends on those in turn, walked as DROP
//! FUNCTION walks it. PostgreSQL 18.6 walks the schema's objects the last
//! made first, so an object reached through two of them is listed under
//! the later one.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use super::super::drop_schema::AGGREGATE_MARK;
use super::{Outside, Removal};
use crate::Engine;
use crate::ddl::function_deps::{Dependent, Walk};

/// What the walk reached: after each held object and after each outside
/// object, the objects reached through it, each with the object it depends
/// on, in the order they are listed.
pub(in crate::ddl) struct Reached {
    pub held: Vec<Vec<(String, String)>>,
    pub outside: Vec<Vec<(String, String)>>,
    pub walk: Walk,
}

impl Reached {
    /// Each held object, then what outside depends on it, each with what
    /// depends on that through routines: the object as a line names it,
    /// and what it depends on (none for the schema itself).
    pub(in crate::ddl) fn listed(
        &self,
        held: &[(String, &'static str, String)],
        outside: &[(usize, Outside)],
    ) -> Vec<(String, Option<String>)> {
        let mut listed: Vec<(String, Option<String>)> = Vec::new();
        for (i, (_, kind, shown)) in held.iter().enumerate() {
            listed.push((alloc::format!("{kind} {shown}"), None));
            for (j, (_, o)) in outside.iter().enumerate().filter(|(_, (at, _))| *at == i) {
                let on = alloc::format!("{} {}", o.on.0, o.on.1);
                listed.push((alloc::format!("{} {}", o.kind, o.shown), Some(on)));
                let more = self.outside[j].iter().cloned();
                listed.extend(more.map(|(d, on)| (d, Some(on))));
            }
            let more = self.held[i].iter().cloned();
            listed.extend(more.map(|(d, on)| (d, Some(on))));
        }
        listed
    }
}

impl Engine {
    pub(in crate::ddl) fn schema_walk(
        &self,
        schema: &str,
        held: &[(String, &'static str, String)],
        outside: &[(usize, Outside)],
        operators: &BTreeMap<String, spg_storage::OperatorKey>,
        bodies: alloc::rc::Rc<crate::ddl::body_collations::BodyIndex>,
    ) -> Reached {
        let cat = self.active_catalog();
        let held_dep = |key: &String, kind: &str| {
            if let Some(op) = operators.get(key).filter(|_| kind == "operator") {
                Some(Dependent::Operator(op.clone()))
            } else if cat.functions().contains_key(key) {
                Some(Dependent::Routine(key.clone()))
            } else if let Some(a) = key.strip_prefix(AGGREGATE_MARK) {
                Some(Dependent::Aggregate(String::from(a)))
            } else {
                matches!(kind, "table" | "view" | "materialized view" | "sequence")
                    .then(|| Dependent::Relation(key.clone()))
            }
        };
        let outside_dep = |o: &Outside| match &o.removal {
            Removal::Relation(k) => Some(Dependent::Relation(k.clone())),
            Removal::Function(k) => Some(Dependent::Routine(k.clone())),
            Removal::Trigger(n, t) => Some(Dependent::Trigger(n.clone(), t.clone())),
            Removal::Default(t, c) => Some(Dependent::Default(t.clone(), c.clone())),
            Removal::Column(t, c) => Some(Dependent::TypeUse(spg_storage::TypeUse::Column {
                table: t.clone(),
                column: c.clone(),
            })),
            _ => None,
        };
        let named = (held.iter().filter_map(|(k, kind, _)| held_dep(k, kind)))
            .chain(outside.iter().filter_map(|(_, o)| outside_dep(o)));
        let mut walk = Walk::within(bodies, schema, named);
        let mut held_after = alloc::vec![Vec::new(); held.len()];
        let mut outside_after = alloc::vec![Vec::new(); outside.len()];
        for (i, (key, kind, shown)) in held.iter().enumerate().rev() {
            for (j, (_, o)) in outside.iter().enumerate().rev() {
                if outside[j].0 != i {
                    continue;
                }
                if let Removal::Function(f) = &o.removal {
                    let mark = walk.mark();
                    let d = Dependent::Routine(f.clone());
                    let on = self.dependent_shown(&d);
                    self.walk_from(&d, &on, &mut walk);
                    outside_after[j] = walk.since(mark);
                }
            }
            let Some(d) = held_dep(key, kind) else {
                continue;
            };
            if matches!(d, Dependent::Aggregate(_) | Dependent::Operator(_)) {
                continue;
            }
            let mark = walk.mark();
            self.walk_from(&d, &alloc::format!("{kind} {shown}"), &mut walk);
            held_after[i] = walk.since(mark);
        }
        Reached {
            held: held_after,
            outside: outside_after,
            walk,
        }
    }
}
