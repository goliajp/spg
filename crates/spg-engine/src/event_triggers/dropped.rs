//! What `pg_event_trigger_dropped_objects` lists for a command: everything
//! the catalog held before it and not after, named as it was, each object
//! ahead of what went because of it.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_sql::ast::{AlterDomainAction, AttributeAction, Statement};
use spg_sql::ast::{AlterObjectKind, AlterPublicationAction, AlterTableTarget as T};
use spg_storage::{Catalog, OidClass, Row, Value};

use super::context::{Address, shown_schema};
use super::links::{PG_ATTRDEF, PG_CLASS, PG_CONSTRAINT, PG_POLICY, PG_REWRITE, PG_TRIGGER};
use super::objects::{CLASSES, Registered, registered};
use crate::Engine;
use crate::system_catalog::object_address::Catalogs;

/// The members of a relation the registry does not number, by the relation
/// and their name or number there.
type Members = BTreeMap<(i64, i64, String), i64>;

/// Whether the command is one that can drop something it tells of: a
/// rename moves a name and an `ALTER COLUMN TYPE` builds anew.
pub(super) fn can_drop(stmt: &Statement, tag: &str) -> bool {
    match stmt {
        Statement::AlterTable(s) => s.targets.iter().any(|t| {
            matches!(
                t,
                T::DropColumn { .. }
                    | T::DropForeignKey { .. }
                    | T::DropIndex { .. }
                    | T::DropPrimaryKey
                    | T::AlterColumnDropDefault { .. }
                    | T::AlterColumnDropNotNull { .. }
                    | T::AlterColumnDropExpression { .. }
            )
        }),
        Statement::AlterDomain { action, .. } => matches!(
            action,
            AlterDomainAction::DropConstraint { .. } | AlterDomainAction::DropNotNull
        ),
        Statement::AlterTypeAttributes { actions, .. } => actions
            .iter()
            .any(|a| matches!(a, AttributeAction::Drop { .. })),
        Statement::AlterPublication(s) => matches!(
            s.action,
            AlterPublicationAction::Drop(_) | AlterPublicationAction::Set(_)
        ),
        Statement::AlterDefaultPrivileges(s) => !s.grant,
        _ => tag.starts_with("DROP "),
    }
}

impl Engine {
    /// The rows for `stmt`, which has run; `before` is the catalog it ran on.
    pub(super) fn dropped_objects(
        &mut self,
        stmt: &Statement,
        before: &mut Catalog,
        was: &Registered,
    ) -> Vec<Row<'static>> {
        let cat = self.active_catalog();
        let now = registered(cat, &CLASSES);
        let mut gone: BTreeSet<Address> = was
            .iter()
            .filter(|(at, (class, key))| !now.contains_key(at) && cat.oid_of(*class, key).is_none())
            .map(|((class, oid), _)| (*class, *oid, 0))
            .collect();
        gone.extend(columns_gone(before, cat, was));
        let kept = self.members(&Catalogs::default());

        core::mem::swap(self.active_catalog_mut(), before);
        let from = Catalogs::default();
        let held = self.members(&from);
        let still = held.iter().filter(|(k, _)| !kept.contains_key(k));
        gone.extend(still.map(|((class, ..), oid)| (*class, *oid, 0)));
        let named = self.dropped_by_name(stmt);
        // dropped and made again under its name
        if matches!(stmt, Statement::AlterTable(_)) {
            gone.extend(&named);
        }
        gone.extend(self.attributes_dropped(stmt));
        let rows = self.rows_of(&from, &gone, &named);
        core::mem::swap(self.active_catalog_mut(), before);
        rows
    }

    fn rows_of(
        &self,
        from: &Catalogs,
        gone: &BTreeSet<Address>,
        named: &[Address],
    ) -> Vec<Row<'static>> {
        if gone.is_empty() {
            return Vec::new();
        }
        let links = self.links(from, gone);
        // a part is not dropped for itself
        let named = named.iter().copied();
        let named = named.filter(|a| gone.contains(a) && !links.whole.contains_key(a));
        let named: Vec<Address> = named.collect();
        // what nothing here took along, a child's column for one, goes first
        let mut roots: Vec<Address> = (gone.iter().copied())
            .filter(|a| !links.dependent.contains(a) && !named.contains(a))
            .collect();
        roots.extend(named);
        let rank = |a: Address| self.made_at(from, a);
        let mut seen = BTreeSet::new();
        let mut order: Vec<Address> = Vec::new();
        for root in roots.iter().chain(gone) {
            links.visit(*root, &rank, &mut seen, &mut order);
        }
        // the list is read from its last entry
        order.reverse();
        order
            .into_iter()
            .filter_map(|a| {
                self.dropped_row(from, a, roots.contains(&a), links.normal.contains(&a))
            })
            .collect()
    }

    /// The objects the command names, which are there.
    fn dropped_by_name(&self, stmt: &Statement) -> Vec<Address> {
        let relation = |n: &String| Some((PG_CLASS, self.relation_reached(n)?, 0));
        let kind =
            |k: AlterObjectKind, n: &String, a: Option<&[String]>| self.object_reached(k, n, a);
        match stmt {
            Statement::DropTable { names, .. }
            | Statement::DropView { names, .. }
            | Statement::DropMaterializedView { names, .. }
            | Statement::DropSequence { names, .. }
            | Statement::DropIndexes { names, .. } => names.iter().filter_map(relation).collect(),
            Statement::DropIndex { name, .. } => relation(name).into_iter().collect(),
            Statement::DropType { names, .. } | Statement::DropDomain { names, .. } => names
                .iter()
                .filter_map(|n| kind(AlterObjectKind::Type, n, None))
                .collect(),
            Statement::DropSchema { names, .. } => names
                .iter()
                .filter_map(|n| kind(AlterObjectKind::Schema, n, None))
                .collect(),
            Statement::DropFunction { items, .. } => items
                .iter()
                .filter_map(|(n, a)| kind(AlterObjectKind::Function, n, a.as_deref()))
                .collect(),
            Statement::DropAggregate { items, .. } => items
                .iter()
                .filter_map(|(n, a)| kind(AlterObjectKind::Aggregate, n, Some(a)))
                .collect(),
            Statement::DropObjects { kind: k, names, .. } => {
                names.iter().filter_map(|n| kind(*k, n, None)).collect()
            }
            Statement::OwnedBy { roles, .. } => {
                let owned = roles.iter().map(|r| self.role_named_by(r));
                let mut owned: Vec<Address> =
                    owned.flat_map(|r| self.owned_addresses(&r)).collect();
                owned.sort_by_key(|a| core::cmp::Reverse(a.1));
                owned
            }
            Statement::AlterTable(s) => (s.targets.iter())
                .filter_map(|t| self.dropped_by_target(&s.name, t))
                .collect(),
            _ => Vec::new(),
        }
    }

    fn dropped_by_target(&self, table: &str, target: &T) -> Option<Address> {
        match target {
            T::DropColumn { column, .. } => {
                let rel = self.relation_reached(table)?;
                Some((PG_CLASS, rel, self.attnum_of(rel, column)?))
            }
            T::DropForeignKey { name, .. } => self.member_reached(PG_CONSTRAINT, table, name),
            T::AlterColumnDropDefault { column } | T::AlterColumnDropExpression { column, .. } => {
                let rel = self.relation_reached(table)?;
                let at = self.attnum_of(rel, column)?.to_string();
                let oid = *self
                    .members(&Catalogs::default())
                    .get(&(PG_ATTRDEF, rel, at))?;
                Some((PG_ATTRDEF, oid, 0))
            }
            _ => None,
        }
    }

    /// The attributes `ALTER TYPE` took from a composite type.
    fn attributes_dropped(&self, stmt: &Statement) -> Vec<Address> {
        let Statement::AlterTypeAttributes { actions, .. } = stmt else {
            return Vec::new();
        };
        let Some((class, rel, _)) = self.altered_object(stmt) else {
            return Vec::new();
        };
        actions
            .iter()
            .filter_map(|a| match a {
                AttributeAction::Drop { name, .. } => {
                    Some((class, rel, self.attnum_of(rel, name)?))
                }
                _ => None,
            })
            .collect()
    }

    fn members(&self, from: &Catalogs) -> Members {
        let mut out = Members::new();
        for (class, catalog, rel, name) in [
            (PG_ATTRDEF, "pg_attrdef", "adrelid", "adnum"),
            (PG_POLICY, "pg_policy", "polrelid", "polname"),
            (PG_REWRITE, "pg_rewrite", "ev_class", "rulename"),
        ] {
            let Some(rows) = from.rows(self, catalog) else {
                continue;
            };
            for row in &rows.rows {
                let own =
                    (rows.get(row, name)).map_or_else(String::new, crate::eval::value_to_text);
                out.insert((class, rows.oid(row, rel), own), rows.oid(row, "oid"));
            }
        }
        out
    }

    fn dropped_row(
        &self,
        from: &Catalogs,
        at: Address,
        original: bool,
        normal: bool,
    ) -> Option<Row<'static>> {
        let named = self.name_object_from(from, at.0, at.1, at.2)?;
        let text = |s: Option<String>| s.map_or(Value::Null, Value::text);
        let list = |v: Vec<String>| Value::TextArray(v.into_iter().map(Some).collect());
        let schema = match at.0 {
            PG_TRIGGER | PG_ATTRDEF | PG_POLICY => named.names.first().cloned(),
            _ => named.schema.map(shown_schema),
        };
        let temporary = schema.as_deref() == Some("pg_temp");
        let name = (at.2 == 0)
            .then_some(named.name)
            .flatten()
            .map(|n| unquoted(&n));
        Some(Row::new(alloc::vec![
            Value::BigInt(at.0),
            Value::BigInt(at.1),
            Value::Int(at.2),
            Value::Bool(original),
            Value::Bool(normal),
            Value::Bool(temporary),
            Value::text(named.kind),
            text(schema),
            text(name),
            Value::text(named.identity),
            list(named.names),
            list(named.args),
        ]))
    }
}

/// The columns gone from the tables that are still there.
fn columns_gone(before: &Catalog, after: &Catalog, was: &Registered) -> Vec<Address> {
    let mut out = Vec::new();
    for ((_, oid), (_, key)) in was.iter().filter(|(_, (c, _))| *c == OidClass::Table) {
        let now = u32::try_from(*oid)
            .ok()
            .and_then(|o| after.object_for_oid(OidClass::Table, o))
            .and_then(|k| after.get_by_key(k));
        let (Some(old), Some(new)) = (before.get_by_key(key), now) else {
            continue;
        };
        let (old, new) = (old.schema(), new.schema());
        let numbers = |s: &spg_storage::TableSchema| -> BTreeSet<i32> {
            (0..s.columns.len())
                .map(|i| i32::from(s.attnum_of(i)))
                .collect()
        };
        let new = numbers(new);
        let lost = numbers(old).into_iter().filter(|n| !new.contains(n));
        out.extend(lost.map(|n| (PG_CLASS, *oid, n)));
    }
    out
}

/// A quoted identifier as it was written.
fn unquoted(name: &str) -> String {
    match name.strip_prefix('"').and_then(|n| n.strip_suffix('"')) {
        Some(inner) => inner.replace("\"\"", "\""),
        None => name.to_string(),
    }
}
