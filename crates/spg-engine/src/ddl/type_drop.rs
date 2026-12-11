//! `DROP TYPE` and `DROP DOMAIN`. PostgreSQL 18.6 refuses to drop a type
//! something still uses — a table column, a composite type's field, a
//! domain built on it — and with CASCADE takes those along.

use spg_sql::namespace::display_key;

use alloc::rc::Rc;

use super::body_collations::BodyIndex;
use super::function_deps::{Dependent as Reached, Walk};
use super::sequence_drop::shown_relation;
use crate::reg_names::visible_type;
use spg_storage::{NonTableKind, TypeUse};

use super::*;

mod uses;

/// What a type's drop takes along.
enum Dependent {
    Type(TypeUse),
    Function(String),
    Cast(String, String),
    Operator(spg_storage::OperatorKey),
    View(String, bool),
}

/// The uses a type's drop takes, each with what depends on it through
/// a function.
pub(crate) struct TypeUses {
    uses: Vec<(Dependent, String)>,
    after: Vec<Vec<(String, String)>>,
}

impl TypeUses {
    pub(crate) fn is_empty(&self) -> bool {
        self.uses.is_empty()
    }
}

/// How the walk knows a use.
fn reached(u: &Dependent) -> Option<Reached> {
    match u {
        Dependent::Function(k) => Some(Reached::Routine(k.clone())),
        Dependent::View(k, _) => Some(Reached::Relation(k.clone())),
        Dependent::Cast(s, t) => Some(Reached::Cast(s.clone(), t.clone())),
        Dependent::Operator(k) => Some(Reached::Operator(k.clone())),
        Dependent::Type(u) => Some(Reached::TypeUse(u.clone())),
    }
}

/// A column of a table that goes too.
fn within(u: &Dependent, gone: &[String]) -> bool {
    matches!(u, Dependent::Type(TypeUse::Column { table, .. }) if gone.contains(table))
}

/// `f(mood2[])`: a function by its name and its key's argument types.
fn function_shown(cat: &spg_storage::Catalog, key: &str) -> String {
    // bare where the path reaches it so
    let shown = |f: &spg_storage::FunctionDef| {
        let bare = spg_sql::namespace::bare_of(&f.name);
        if cat.functions_on_path(bare).iter().any(|g| g.name == f.name) {
            String::from(bare)
        } else {
            display_key(&f.name)
        }
    };
    let name = cat
        .functions()
        .get(key)
        .map_or_else(|| String::from(key), shown);
    let args = key
        .split_once('(')
        .map_or("", |(_, a)| a)
        .trim_end_matches(')');
    // a temporary table's row type, kept as `pg_temp.t`, is shown as it is reached
    let args: Vec<String> = (args.split(',').filter(|a| !a.is_empty()))
        .map(|a| {
            if a.trim().starts_with("pg_temp.") {
                crate::system_catalog::proc_args::shown_type_word(cat, a.trim())
            } else {
                String::from(a)
            }
        })
        .collect();
    alloc::format!("{name}({})", args.join(","))
}

impl Engine {
    pub(crate) fn exec_drop_domain(
        &mut self,
        names: &[String],
        if_exists: bool,
        cascade: bool,
    ) -> Result<QueryResult, EngineError> {
        let mut removed = 0usize;
        let bodies = Rc::new(BodyIndex::of(self.active_catalog()));
        for name in names {
            let key = self
                .active_catalog()
                .user_type_key(name)
                .unwrap_or_else(|| spg_sql::namespace::unreached_key(name));
            let cat = self.active_catalog();
            if !cat.domain_types().contains_key(&key) {
                let other_type = cat.user_type_key(name).is_some()
                    || crate::conversions::regtype_name_to_oid(&name.to_ascii_lowercase())
                        .is_some();
                if other_type {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "\"{}\" is not a domain",
                        spg_sql::namespace::display_key(name)
                    )));
                }
                self.type_target_missing(&key, if_exists)?;
                continue;
            }
            self.require_type_owner(&key, name)?;
            self.settle_type_uses("type", &key, cascade, &bodies)?;
            self.drop_user_type(&key);
            removed += 1;
        }
        Ok(QueryResult::CommandOk {
            affected: removed,
            modified_catalog: removed > 0 && self.catalog_change_is_committed(),
        })
    }

    /// `DROP TYPE` covers enums and composite types (PostgreSQL groups
    /// `CREATE TYPE … AS ENUM` and `CREATE TYPE … AS (…)` under it).
    pub(crate) fn exec_drop_type(
        &mut self,
        names: &[String],
        if_exists: bool,
        cascade: bool,
    ) -> Result<QueryResult, EngineError> {
        let mut removed = 0usize;
        let bodies = Rc::new(BodyIndex::of(self.active_catalog()));
        for name in names {
            let key = self
                .active_catalog()
                .user_type_key(name)
                .unwrap_or_else(|| spg_sql::namespace::unreached_key(name));
            let cat = self.active_catalog();
            if let Some((def, true)) = cat.range_type_of(&key) {
                return Err(super::range_type::required_by(&key, &def.name, cat));
            }
            if !cat.enum_types().contains_key(&key)
                && !cat.composite_types().contains_key(&key)
                && !cat.domain_types().contains_key(&key)
                && cat.range_type_of(&key).is_none()
            {
                self.type_target_missing(&key, if_exists)?;
                continue;
            }
            self.require_type_owner(&key, name)?;
            self.settle_type_uses("type", &key, cascade, &bodies)?;
            self.drop_user_type(&key);
            removed += 1;
        }
        Ok(QueryResult::CommandOk {
            affected: removed,
            modified_catalog: removed > 0 && self.catalog_change_is_committed(),
        })
    }

    /// Each use's refusal line, then those of what depends on it through
    /// a function.
    pub(crate) fn type_lines(&self, plan: &TypeUses) -> Vec<String> {
        let cat = self.active_catalog();
        (plan.uses.iter().zip(&plan.after))
            .flat_map(|((u, on), after)| {
                let more = after
                    .iter()
                    .map(|(d, on)| alloc::format!("{d} depends on {on}"));
                core::iter::once(use_line(describe_use(cat, u), on)).chain(more)
            })
            .collect()
    }

    /// Refuse the drop while anything uses the type, or with CASCADE take
    /// every use along: through domains built on it, whose own uses go
    /// too, and the functions taking or returning it.
    pub(crate) fn settle_type_uses(
        &mut self,
        kind: &str,
        key: &str,
        cascade: bool,
        bodies: &Rc<BodyIndex>,
    ) -> Result<(), EngineError> {
        let mut walk = Walk::named(Rc::clone(bodies), []);
        let plan = self.plan_type_uses(key, &[], &mut walk);
        if plan.is_empty() {
            return Ok(());
        }
        if !cascade {
            let mut detail = String::new();
            for (i, line) in self.type_lines(&plan).into_iter().enumerate() {
                let head = if i == 0 { "DETAIL:  " } else { "" };
                detail.push_str(&alloc::format!("{head}{line}\n"));
            }
            return Err(EngineError::Unsupported(alloc::format!(
                "cannot drop {kind} {} because other objects depend on it\n\
                 {detail}HINT:  Use DROP ... CASCADE to drop the dependent objects too.",
                visible_type(self.active_catalog(), key)
            )));
        }
        let told = self.type_told(&plan);
        self.take_dependents(walk.into_deps())?;
        self.drop_type_uses(plan, bodies)?;
        self.notice_dropped(&told);
        Ok(())
    }

    /// One cascade notice for the objects `told` names (`view tv`), as
    /// PostgreSQL words it: the one, or how many and then each.
    pub(crate) fn notice_dropped(&mut self, told: &[String]) {
        match told {
            [] => {}
            [one] => self.notice(alloc::format!("drop cascades to {one}")),
            many => {
                let mut msg = alloc::format!("drop cascades to {} other objects", many.len());
                for (i, what) in many.iter().enumerate() {
                    let head = if i == 0 { "\nDETAIL:  " } else { "\n" };
                    msg.push_str(&alloc::format!("{head}drop cascades to {what}"));
                }
                self.notice(msg);
            }
        }
    }

    /// The cascade's notice lines for what `plan` takes (`column r of
    /// table u`), for the caller to word with its own.
    pub(crate) fn type_told(&self, plan: &TypeUses) -> Vec<String> {
        let cat = self.active_catalog();
        (plan.uses.iter().zip(&plan.after))
            .flat_map(|((u, _), after)| {
                let (k, w) = describe_use(cat, u);
                let more = after.iter().map(|(d, _)| d.clone());
                core::iter::once(alloc::format!("{k} {w}")).chain(more)
            })
            .collect()
    }

    /// Take the uses `plan` found; what depends on them through a function
    /// is the walk's, taken before.
    pub(crate) fn drop_type_uses(
        &mut self,
        plan: TypeUses,
        bodies: &Rc<BodyIndex>,
    ) -> Result<(), EngineError> {
        let mut bodies = Some(Rc::clone(bodies));
        // a view reading a column goes before the column, as part of this drop
        let (views, rest): (Vec<_>, Vec<_>) =
            (plan.uses.into_iter()).partition(|(u, _)| matches!(u, Dependent::View(..)));
        for (u, _) in views.into_iter().chain(rest) {
            match u {
                Dependent::Type(u) => self.take_type_use(u)?,
                Dependent::Function(k) => {
                    self.active_catalog_mut().drop_function_by_key(&k);
                }
                Dependent::Cast(s, t) => {
                    self.active_catalog_mut().drop_user_cast(&s, &t);
                }
                Dependent::Operator(k) => {
                    self.active_catalog_mut().drop_user_operator(&k);
                }
                Dependent::View(k, true) => {
                    self.exec_drop_materialized_view(&[k], true)?;
                }
                Dependent::View(k, false) => {
                    self.drop_views(&[k], true, true, &mut bodies)?;
                }
            }
        }
        Ok(())
    }

    /// Take a column, composite field or domain using a type.
    pub(crate) fn take_type_use(&mut self, u: TypeUse) -> Result<(), EngineError> {
        match u {
            TypeUse::Column { table, column } => {
                self.drop_column_from(&table, column, true, true, super::Reach::FromParent)?;
            }
            TypeUse::Field { composite, field } => {
                self.active_catalog_mut()
                    .drop_composite_field(&composite, &field);
            }
            TypeUse::Domain { domain } => self.drop_user_type(&domain),
        }
        Ok(())
    }

    /// What uses the row type of relation `key`, reached by a walk without the DROP naming
    /// it, taken on `walk` each after what depends on it; read back, after the relation and
    /// before what reads it, as PG 18.6 lists them. A use already reached is listed there.
    pub(crate) fn walk_row_type_uses(&self, key: &str, walk: &mut Walk) {
        let mut uses: Vec<(Dependent, String)> = Vec::new();
        self.collect_type_uses(key, &mut uses, walk.bodies());
        // a column of a table the statement drops goes with the table
        uses.retain(|(u, _)| !within(u, &walk.tables));
        let mut found = Vec::new();
        for (u, on) in uses {
            let d = reached(&u).expect("every use of a type is reached as one");
            if !walk.reach(&d) {
                found.push((d, on));
            }
        }
        for (d, on) in found.into_iter().rev() {
            let shown = self.dependent_shown(&d);
            self.walk_from(&d, &shown, walk);
            walk.take(d, shown, on);
        }
    }

    /// What uses the type `key`, the columns of the relations `gone` aside,
    /// and what depends on each function among them, walked on `walk` as
    /// DROP FUNCTION walks it. A use the walk reached already is listed
    /// where it was reached.
    pub(crate) fn plan_type_uses(&self, key: &str, gone: &[String], walk: &mut Walk) -> TypeUses {
        let mut uses: Vec<(Dependent, String)> = Vec::new();
        self.collect_type_uses(key, &mut uses, walk.bodies());
        uses.retain(|(u, _)| !within(u, gone) && !reached(u).is_some_and(|d| walk.has(&d)));
        for d in uses.iter().filter_map(|(u, _)| reached(u)) {
            walk.reach(&d);
        }
        let mut after = Vec::with_capacity(uses.len());
        for (u, _) in &uses {
            let mark = walk.mark();
            if let Dependent::Function(k) = u {
                let d = Reached::Routine(k.clone());
                let on = self.dependent_shown(&d);
                self.walk_from(&d, &on, walk);
            }
            after.push(walk.since(mark));
        }
        TypeUses { uses, after }
    }

    /// `ALTER COLUMN … TYPE` is refused while a column holds the table's rows.
    pub(crate) fn refuse_if_row_type_used(&self, tbl: &str) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let key = cat.get(tbl).map(|t| t.schema().name.clone());
        match key.and_then(|k| self.first_column_using(&k)) {
            Some((table, column)) => Err(EngineError::Unsupported(alloc::format!(
                "cannot alter table \"{}\" because column \"{}.{column}\" uses its row type",
                display_key(tbl),
                display_key(&table)
            ))),
            None => Ok(()),
        }
    }

    fn drop_user_type(&mut self, key: &str) {
        let cat = self.active_catalog_mut();
        if let Some(oid) = cat.oid_of(spg_storage::OidClass::Type, key) {
            cat.set_type_acl(oid, None);
        }
        if cat.drop_enum_type(key) {
            cat.clear_object_owner(NonTableKind::EnumType, key);
        }
        if cat.drop_composite_type(key) {
            cat.clear_object_owner(NonTableKind::CompositeType, key);
        }
        if cat.drop_domain_type(key) {
            cat.clear_object_owner(NonTableKind::DomainType, key);
        }
        if cat.drop_range_type(key) {
            cat.clear_object_owner(NonTableKind::RangeType, key);
        }
    }
}

/// A use of a type as the refusal words it: `column r of table u depends on type t`.
fn use_line((kind, what): (&str, String), on: &str) -> String {
    alloc::format!("{kind} {what} depends on {on}")
}

/// How a line names a column, composite field or domain using a type.
pub(crate) fn type_use_shown(cat: &spg_storage::Catalog, u: &TypeUse) -> String {
    let (kind, what) = describe_use(cat, &Dependent::Type(u.clone()));
    alloc::format!("{kind} {what}")
}

/// What a use of a type is, and its name, as a refusal or a cascade notice words it.
fn describe_use(cat: &spg_storage::Catalog, u: &Dependent) -> (&'static str, String) {
    match u {
        Dependent::Type(TypeUse::Column { table, column }) => (
            "column",
            alloc::format!("{column} of table {}", shown_relation(cat, table)),
        ),
        Dependent::Type(TypeUse::Field { composite, field }) => (
            "column",
            alloc::format!("{field} of composite type {}", visible_type(cat, composite)),
        ),
        Dependent::Type(TypeUse::Domain { domain }) => ("type", visible_type(cat, domain)),
        Dependent::Function(k) => ("function", function_shown(cat, k)),
        Dependent::Cast(s, t) => ("cast", crate::user_casts::cast_shown(cat, s, t)),
        Dependent::Operator(k) => ("operator", crate::user_operators::signature(cat, k)),
        Dependent::View(k, true) => ("materialized view", shown_relation(cat, k)),
        Dependent::View(k, false) => ("view", shown_relation(cat, k)),
    }
}
