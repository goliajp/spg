//! The walk of what depends on the objects a DROP names, in PostgreSQL
//! 18.6's order: each object's dependents the last made first, depth
//! first, an object reached once and listed under the first object found
//! holding it; read back reversed, the first made comes first, each with
//! what depends on it after it.

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

use super::Dependent;
use crate::Engine;
use crate::ddl::body_collations::BodyIndex;

/// What a DROP reaches beyond the objects it names.
pub(crate) struct Walk {
    /// the routine bodies, read once for the whole DROP
    bodies: Rc<BodyIndex>,
    /// each object reached with the one it was found depending on, in the
    /// order its own dependents were done
    told: Vec<(String, String)>,
    /// the objects to take, each after what depends on it
    deps: Vec<Dependent>,
    /// the objects reached, the named ones among them
    present: Vec<Dependent>,
    /// a schema that goes: what it holds goes with it, unlisted
    inside: Option<String>,
    /// the tables the statement drops, whose columns go with them
    pub(crate) tables: Vec<String>,
}

impl Walk {
    /// A walk from the objects a statement names, which are none of each
    /// other's dependents.
    pub(crate) fn named(
        bodies: impl Into<Rc<BodyIndex>>,
        named: impl IntoIterator<Item = Dependent>,
    ) -> Self {
        Self {
            bodies: bodies.into(),
            told: Vec::new(),
            deps: Vec::new(),
            present: named.into_iter().collect(),
            inside: None,
            tables: Vec::new(),
        }
    }

    /// The routine bodies this walk reads.
    pub(crate) fn bodies(&self) -> &Rc<BodyIndex> {
        &self.bodies
    }

    /// Whether `d` is already reached, marking nothing.
    pub(crate) fn has(&self, d: &Dependent) -> bool {
        self.present.contains(d)
    }

    /// A walk from the objects schema `schema` holds, the schema's drop
    /// taking whatever else it holds too.
    pub(crate) fn within(
        bodies: impl Into<Rc<BodyIndex>>,
        schema: &str,
        named: impl IntoIterator<Item = Dependent>,
    ) -> Self {
        Self {
            inside: Some(String::from(schema)),
            ..Self::named(bodies, named)
        }
    }

    /// Whether `d` is already reached, and marks it reached.
    pub(crate) fn reach(&mut self, d: &Dependent) -> bool {
        if self.present.contains(d) {
            return true;
        }
        let owner = match d {
            Dependent::Relation(k) | Dependent::Routine(k) | Dependent::Aggregate(k) => Some(k),
            Dependent::Default(t, _)
            | Dependent::Check(t, _)
            | Dependent::Generated(t, _)
            | Dependent::Index(t, _) => Some(t),
            Dependent::DomainCheck(d, _) => Some(d),
            Dependent::Trigger(_, t) => Some(t),
            Dependent::TypeUse(u) => Some(match u {
                spg_storage::TypeUse::Column { table, .. } => table,
                spg_storage::TypeUse::Field { composite, .. } => composite,
                spg_storage::TypeUse::Domain { domain } => domain,
            }),
            _ => None,
        };
        let held = |k: &&String| self.inside.as_deref() == Some(spg_sql::namespace::schema_of(k));
        if owner.is_some_and(|k| held(&k)) {
            return true;
        }
        self.present.push(d.clone());
        false
    }

    /// Take `d`, which a line names as `shown`, found depending on `on`,
    /// after what depends on it.
    pub(crate) fn take(&mut self, d: Dependent, shown: String, on: String) {
        self.told.push((shown, on));
        self.deps.push(d);
    }

    /// A line for an object taken outside the walk's own list.
    pub(crate) fn tell(&mut self, what: String, on: String) {
        self.told.push((what, on));
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.told.is_empty()
    }

    /// How many objects the walk has reached beyond the named ones.
    pub(crate) fn mark(&self) -> usize {
        self.told.len()
    }

    /// The objects reached since `mark`, each with the one it depends on,
    /// the first made first, each with what depends on it after it.
    pub(crate) fn since(&self, mark: usize) -> Vec<(String, String)> {
        self.told[mark..].iter().rev().cloned().collect()
    }

    /// The objects reached from `from` up to `to`, as [`Self::since`] orders them.
    pub(crate) fn between(&self, from: usize, to: usize) -> Vec<(String, String)> {
        self.told[from..to].iter().rev().cloned().collect()
    }

    /// The objects reached before `mark`, as [`Self::since`] orders them.
    pub(crate) fn until(&self, mark: usize) -> Vec<(String, String)> {
        self.told[..mark].iter().rev().cloned().collect()
    }

    /// The DETAIL lines, `view v depends on function k()`.
    pub(crate) fn lines(&self) -> Vec<String> {
        let line = |(d, on): &(String, String)| alloc::format!("{d} depends on {on}");
        self.told.iter().rev().map(line).collect()
    }

    /// How the cascade notice names each object reached.
    pub(crate) fn dropped(&self) -> Vec<String> {
        self.told.iter().rev().map(|(d, _)| d.clone()).collect()
    }

    pub(crate) fn into_deps(self) -> Vec<Dependent> {
        self.deps
    }
}

impl Engine {
    /// Reach `d`, found depending on `on`: what depends on it first, then it.
    pub(crate) fn visit(&self, d: Dependent, on: &str, walk: &mut Walk) {
        if walk.reach(&d) {
            return;
        }
        let shown = self.dependent_shown(&d);
        self.walk_from(&d, &shown, walk);
        walk.told.push((shown, String::from(on)));
        walk.deps.push(d);
    }

    /// Reach what depends on `d`, which a line names as `on`.
    pub(crate) fn walk_from(&self, d: &Dependent, on: &str, walk: &mut Walk) {
        let direct = match d {
            Dependent::Routine(f) => self.function_direct(f, walk.bodies()),
            Dependent::Aggregate(a) => {
                let views = self.views_calling_aggregate(a).into_iter();
                views.map(|(_, v)| self.relation_dependent(v)).collect()
            }
            Dependent::Relation(v) => self.relation_direct(v, walk.bodies()),
            Dependent::Generated(t, c) => (self.views_reading(t, c).into_iter())
                .map(|(_, v)| self.relation_dependent(v))
                .collect(),
            _ => return,
        };
        for (_, d) in sorted(direct) {
            self.visit(d, on, walk);
        }
        // a view's row type goes with it, and what uses the type with it
        if let Dependent::Relation(v) = d {
            self.walk_row_type_uses(v, walk);
        }
    }

    fn relation_dependent(&self, key: String) -> (Option<i64>, Dependent) {
        let at = crate::system_catalog::relation_oid(self.active_catalog(), &key);
        (at, Dependent::Relation(key))
    }

    fn routine_dependent(&self, key: String) -> (Option<i64>, Dependent) {
        let at = self.function_oid(&key);
        (at, Dependent::Routine(key))
    }

    fn function_oid(&self, key: &str) -> Option<i64> {
        let cat = self.active_catalog();
        cat.oid_of(spg_storage::OidClass::Function, key)
            .map(i64::from)
    }

    /// The views reading relation `key` and the routines whose body reads it.
    pub(crate) fn relation_direct(
        &self,
        key: &str,
        bodies: &BodyIndex,
    ) -> Vec<(Option<i64>, Dependent)> {
        let views = self.dependent_views(key).into_iter();
        let views = views.filter(|(_, of)| of.eq_ignore_ascii_case(key));
        let mut out: Vec<_> = views.map(|(v, _)| self.relation_dependent(v)).collect();
        let routines = self.routines_on_relation(key, bodies).into_iter();
        out.extend(routines.map(|f| self.routine_dependent(f)));
        out
    }

    /// What depends on function `fkey` itself.
    fn function_direct(&self, fkey: &str, bodies: &BodyIndex) -> Vec<(Option<i64>, Dependent)> {
        use spg_storage::OidClass;
        let cat = self.active_catalog();
        let oid = |class, key: &str| cat.oid_of(class, key).map(i64::from);
        let mut out: Vec<_> = (self.routines_calling(fkey, bodies).into_iter())
            .map(|(f, _)| self.routine_dependent(f))
            .collect();
        for a in self.aggregates_using(fkey) {
            out.push((self.function_oid(&a), Dependent::Aggregate(a)));
        }
        let views = self.views_calling_function(fkey).into_iter();
        out.extend(views.map(|v| self.relation_dependent(v)));
        let table_oid = |t: &str| crate::system_catalog::relation_oid(cat, t);
        for d in self.table_parts_calling(fkey) {
            let at = match &d {
                Dependent::Default(t, _) | Dependent::Generated(t, _) => table_oid(t),
                Dependent::Check(t, n) => {
                    crate::system_catalog::constraint_oids::table_constraint_oid(cat, t, n)
                }
                Dependent::Index(t, n) => {
                    table_oid(t).and_then(|o| oid(OidClass::Index, &alloc::format!("{o}/{n}")))
                }
                _ => None,
            };
            out.push((at, d));
        }
        for (domain, n) in self.domain_checks_calling(fkey) {
            let typ = oid(OidClass::Type, &domain);
            let at = typ.and_then(|t| oid(OidClass::Constraint, &alloc::format!("d{t}/{n}")));
            out.push((at, Dependent::DomainCheck(domain, n)));
        }
        for (s, t) in self.casts_calling(fkey) {
            let at = oid(OidClass::Cast, &spg_storage::cast_key(&s, &t));
            out.push((at, Dependent::Cast(s, t)));
        }
        for k in self.operators_calling(fkey) {
            let at = oid(OidClass::Operator, &spg_storage::operator_oid_key(&k));
            out.push((at, Dependent::Operator(k)));
        }
        for name in self.event_triggers_calling(fkey) {
            let at = oid(OidClass::EventTrigger, &name);
            out.push((at, Dependent::EventTrigger(name)));
        }
        for (name, table) in self.triggers_calling(fkey) {
            let key = crate::system_catalog::ri_triggers::trigger_key(cat, &table, &name);
            let at = key.and_then(|k| oid(OidClass::Trigger, &k));
            out.push((at, Dependent::Trigger(name, table)));
        }
        out
    }

    /// How a dependency line names `d`.
    pub(crate) fn dependent_shown(&self, d: &Dependent) -> String {
        let cat = self.active_catalog();
        let rel = |k: &str| super::super::shown_relation(cat, k);
        match d {
            Dependent::Relation(v) => alloc::format!("{} {}", self.relation_kind(v), rel(v)),
            Dependent::Routine(f) => {
                let def = cat
                    .functions()
                    .get(f)
                    .expect("a routine reached is in the catalog");
                crate::ddl::body_collations::routine_shown(cat, def)
            }
            Dependent::Aggregate(a) => alloc::format!("function {}", self.aggregate_shown(a)),
            Dependent::Default(t, c) => {
                alloc::format!("default value for column {c} of table {}", rel(t))
            }
            Dependent::Check(t, n) => alloc::format!("constraint {n} on table {}", rel(t)),
            Dependent::Generated(t, c) => alloc::format!("column {c} of table {}", rel(t)),
            // PostgreSQL 18.6 names a domain's constraint without its domain
            Dependent::DomainCheck(_, n) => alloc::format!("constraint {n}"),
            Dependent::Index(_, n) => alloc::format!("index {n}"),
            Dependent::Cast(s, t) => {
                alloc::format!("cast {}", crate::user_casts::cast_shown(cat, s, t))
            }
            Dependent::Operator(k) => {
                alloc::format!("operator {}", crate::user_operators::signature(cat, k))
            }
            Dependent::EventTrigger(name) => alloc::format!("event trigger {name}"),
            Dependent::Trigger(name, table) => {
                alloc::format!("trigger {name} on table {}", rel(table))
            }
            Dependent::TypeUse(u) => crate::ddl::type_drop::type_use_shown(cat, u),
        }
    }
}

/// `direct` the last made first, as PostgreSQL walks an object's dependents.
pub(crate) fn sorted(mut direct: Vec<(Option<i64>, Dependent)>) -> Vec<(Option<i64>, Dependent)> {
    direct.sort_by_key(|(at, _)| core::cmp::Reverse(*at));
    direct
}
