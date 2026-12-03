//! What `pg_event_trigger_ddl_commands` lists for a command: the objects it
//! made, found by comparing the catalog before and after it, and those it
//! altered, found by name before it ran.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    AllInSchemaKind, AlterDomainAction, AlterIndexTarget, AlterObjectKind, AlterPublicationAction,
    AlterTableTarget, AttributeAction, DefaultPrivObjects, GrantObject, RoutineKind, Statement,
    ValidateOnlyKind,
};
use spg_storage::{Catalog, OidClass};

use super::context::{Address, Done};
use super::objects::{Registered, catalog_of, made, registered};
use super::tables::table_altered;
use crate::Engine;
use crate::system_catalog as sc;

const PG_CLASS: i64 = 1259;
const PG_CONSTRAINT: i64 = 2606;

pub(super) const SEQUENCES: [OidClass; 2] = [OidClass::Sequence, OidClass::SerialSequence];
pub(super) const INDEXES: [OidClass; 3] = [
    OidClass::Index,
    OidClass::ConstraintIndex,
    OidClass::IndexDecl,
];

/// The registry class of the one object a `CREATE` makes.
fn class_made(stmt: &Statement) -> Option<OidClass> {
    Some(match stmt {
        Statement::CreateMaterializedView(_) => OidClass::Table,
        Statement::CreateView(_) => OidClass::View,
        Statement::CreateSequence(_) => OidClass::Sequence,
        Statement::CreateType(_) | Statement::CreateDomain(_) => OidClass::Type,
        Statement::CreateSchema(_) => OidClass::Schema,
        Statement::CreateFunction(_) | Statement::CreateAggregate { .. } => OidClass::Function,
        Statement::CreateConversion { .. } => OidClass::Conversion,
        Statement::CreateCollation { .. } => OidClass::Collation,
        Statement::CreateTsConfig { .. } => OidClass::TsConfig,
        Statement::CreateTsDictionary { .. } => OidClass::TsDict,
        Statement::CreateStatistics { .. } => OidClass::StatisticsExt,
        Statement::CreateCast(_) => OidClass::Cast,
        Statement::CreateOperator(_) => OidClass::Operator,
        Statement::CreatePublication(_) => OidClass::Publication,
        Statement::ValidateOnly {
            kind: ValidateOnlyKind::ExtensionAvailable,
            ..
        } => OidClass::Extension,
        _ => return None,
    })
}

/// The classes whose new objects `pg_event_trigger_ddl_commands` lists for
/// `stmt`: what [`Engine::commands_done`] compares before and after it.
pub(super) fn classes_told(stmt: &Statement) -> Vec<OidClass> {
    match stmt {
        Statement::CreateTable(_) => super::objects::CLASSES.to_vec(),
        Statement::CreateIndex(_) => INDEXES.to_vec(),
        Statement::CreateView(_) => alloc::vec![OidClass::View],
        Statement::AlterTable(_) => SEQUENCES.to_vec(),
        Statement::AlterPublication(_) => {
            alloc::vec![OidClass::PublicationRel, OidClass::PublicationNamespace]
        }
        _ => class_made(stmt).into_iter().collect(),
    }
}

/// The kind of object a `GRANT` names; `None` for a shared one, whose
/// `GRANT` fires no event trigger.
pub(super) const fn granted_kind(object: &GrantObject) -> Option<&'static str> {
    Some(match object {
        GrantObject::Tables(_)
        | GrantObject::AllInSchema {
            kind: AllInSchemaKind::Tables,
            ..
        } => "TABLE",
        GrantObject::Sequences(_)
        | GrantObject::AllInSchema {
            kind: AllInSchemaKind::Sequences,
            ..
        } => "SEQUENCE",
        GrantObject::Schemas(_) => "SCHEMA",
        GrantObject::Functions { kind, .. } => match kind {
            RoutineKind::Function => "FUNCTION",
            RoutineKind::Procedure => "PROCEDURE",
            RoutineKind::Routine => "ROUTINE",
        },
        GrantObject::AllInSchema { .. } => "FUNCTION",
        GrantObject::Types { domain: true, .. } => "DOMAIN",
        GrantObject::Types { .. } => "TYPE",
        GrantObject::LargeObjects(_) => "LARGE OBJECT",
        GrantObject::Languages(_) => "LANGUAGE",
        GrantObject::ForeignDataWrappers(_) => "FOREIGN DATA WRAPPER",
        GrantObject::ForeignServers(_) => "FOREIGN SERVER",
        _ => return None,
    })
}

const fn defaults_kind(objects: DefaultPrivObjects) -> &'static str {
    match objects {
        DefaultPrivObjects::Tables => "TABLES",
        DefaultPrivObjects::Sequences => "SEQUENCES",
        DefaultPrivObjects::Functions => "FUNCTIONS",
        DefaultPrivObjects::Types => "TYPES",
        DefaultPrivObjects::Schemas => "SCHEMAS",
    }
}

impl Engine {
    /// The oid of the relation `name` reaches.
    pub(super) fn relation_reached(&self, name: &str) -> Option<i64> {
        let cat = self.active_catalog();
        sc::relation_oid_on_path(cat, name)
            .or_else(|| sc::relation_oid(cat, name))
            .or_else(|| sc::index_for_key(cat, name).map(|ix| ix.oid))
    }

    /// What `COMMENT ON kind name` would be on.
    fn commented(&self, kind: &str, name: &str, args: Option<&[String]>) -> Option<Address> {
        let (target, _) = self.comment_target(kind, name, args).ok()??;
        let (oid, class, sub) = crate::comment_on::description_row(self.active_catalog(), &target)?;
        Some((i64::from(class), i64::from(oid), sub))
    }

    fn numbered(&self, class: OidClass, key: &str) -> Option<Address> {
        let oid = self.active_catalog().oid_of(class, key)?;
        Some((catalog_of(class)?, i64::from(oid), 0))
    }

    /// A member of a relation: its trigger, policy, rule or constraint `name`.
    pub(super) fn member_reached(&self, class: i64, relation: &str, name: &str) -> Option<Address> {
        let rel = self.relation_reached(relation)?;
        let (catalog, rel_col, name_col) = match class {
            2620 => ("pg_trigger", "tgrelid", "tgname"),
            3256 => ("pg_policy", "polrelid", "polname"),
            2618 => ("pg_rewrite", "ev_class", "rulename"),
            _ => ("pg_constraint", "conrelid", "conname"),
        };
        let rows = sc::object_address::Catalogs::default().rows(self, catalog)?;
        let named = |v: Option<&spg_storage::Value<'_>>| {
            v.is_some_and(|v| crate::eval::value_to_text(v) == name)
        };
        let row = (rows.rows.iter())
            .find(|r| rows.oid(r, rel_col) == rel && named(rows.get(r, name_col)))?;
        Some((class, rows.oid(row, "oid"), 0))
    }

    /// What an `ALTER` or a `COMMENT` is on, found before it runs: its oid
    /// outlives a rename.
    pub(super) fn altered_object(&self, stmt: &Statement) -> Option<Address> {
        match stmt {
            Statement::AlterTable(s) => {
                let rel = self.relation_reached(&s.name)?;
                if let [AlterTableTarget::RenameConstraint { old, .. }] = s.targets.as_slice() {
                    return self.member_reached(PG_CONSTRAINT, &s.name, old);
                }
                let sub = match s.targets.as_slice() {
                    [AlterTableTarget::RenameColumn { old, .. }] => self.attnum_of(rel, old)?,
                    _ => 0,
                };
                Some((PG_CLASS, rel, sub))
            }
            Statement::AlterIndex(s) => Some((PG_CLASS, self.relation_reached(&s.name)?, 0)),
            Statement::AlterViewOptions(s) => Some((PG_CLASS, self.relation_reached(&s.name)?, 0)),
            Statement::AlterSequence(s) => Some((PG_CLASS, self.relation_reached(&s.name)?, 0)),
            Statement::RefreshMaterializedView { name, .. } => {
                Some((PG_CLASS, self.relation_reached(name)?, 0))
            }
            Statement::AlterObjectRename {
                kind, name, args, ..
            }
            | Statement::AlterObjectOwner {
                kind, name, args, ..
            }
            | Statement::AlterObjectOther {
                kind, name, args, ..
            }
            | Statement::AlterObjectSetSchema {
                kind, name, args, ..
            } => self.object_reached(*kind, name, args.as_deref()),
            Statement::AlterTypeRenameValue { type_name, .. }
            | Statement::AlterTypeAddValue { type_name, .. } => {
                self.commented("type", type_name, None)
            }
            Statement::AlterTypeAttributes { type_name, actions } => {
                let (_, ty, _) = self.commented("type", type_name, None)?;
                let key = self.type_key_for_oid(ty)?;
                let rel = sc::user_types::composite_relation_oid(self.active_catalog(), &key);
                let sub = match actions.as_slice() {
                    [AttributeAction::Rename { from, .. }] => self.attnum_of(rel, from)?,
                    _ => 0,
                };
                Some((PG_CLASS, rel, sub))
            }
            Statement::AlterDomain { name, action } => {
                let domain = self.commented("domain", name, None)?;
                match action {
                    AlterDomainAction::RenameConstraint(old, _) => {
                        self.numbered(OidClass::Constraint, &alloc::format!("d{}/{old}", domain.1))
                    }
                    _ => Some(domain),
                }
            }
            Statement::RefreshCollationVersion(name) => self.commented("collation", name, None),
            Statement::AlterTsMapping { name, .. } => {
                self.commented("text search configuration", name, None)
            }
            Statement::AlterTsDictionary { name, .. } => {
                self.object_reached(AlterObjectKind::TsDict, name, None)
            }
            Statement::AlterStatisticsTarget { name, .. } => {
                self.object_reached(AlterObjectKind::Statistics, name, None)
            }
            Statement::AlterPublication(s) => {
                self.object_reached(AlterObjectKind::Publication, &s.name, None)
            }
            Statement::AlterOperator(s) => {
                let cat = self.active_catalog();
                let ty = |w: &str| crate::user_casts::type_key(cat, w);
                let left = s.left.as_deref().map_or(Some(String::new()), ty)?;
                let right = ty(&s.right)?;
                let (key, _) = (cat.operators_named(&s.name).into_iter())
                    .find(|((_, l, r), _)| *l == left && *r == right)?;
                self.numbered(OidClass::Operator, &spg_storage::operator_oid_key(key))
            }
            Statement::CommentOn {
                kind, name, args, ..
            } => self.commented(kind, name, args.as_deref()),
            _ => None,
        }
    }

    pub(super) fn object_reached(
        &self,
        kind: AlterObjectKind,
        name: &str,
        args: Option<&[String]>,
    ) -> Option<Address> {
        let word = match kind {
            AlterObjectKind::Sequence
            | AlterObjectKind::View
            | AlterObjectKind::MaterializedView => {
                return Some((PG_CLASS, self.relation_reached(name)?, 0));
            }
            AlterObjectKind::TsDict => {
                let key = self.find_ts_dict(name).ok()??;
                return self.numbered(OidClass::TsDict, &key);
            }
            AlterObjectKind::Statistics => {
                let key = self.find_statistics(name).ok()??;
                return self.numbered(OidClass::StatisticsExt, &key);
            }
            AlterObjectKind::Publication => {
                let oid = self.active_catalog().publication_oid(name)?;
                return Some((6104, i64::from(oid), 0));
            }
            AlterObjectKind::Type => "type",
            AlterObjectKind::Function => "function",
            AlterObjectKind::Aggregate => "aggregate",
            AlterObjectKind::Schema => "schema",
            AlterObjectKind::Conversion => "conversion",
            AlterObjectKind::Collation => "collation",
            AlterObjectKind::TsConfig => "text search configuration",
            AlterObjectKind::Database
            | AlterObjectKind::LargeObject
            | AlterObjectKind::Subscription => return None,
        };
        self.commented(word, name, args)
    }

    /// The number of `column` in the relation or composite type `rel`.
    pub(super) fn attnum_of(&self, rel: i64, column: &str) -> Option<i32> {
        let cat = self.active_catalog();
        let key = sc::relation_key_for_oid(cat, rel)?;
        if let Some(t) = cat.get_by_key(&key) {
            let schema = t.schema();
            let at = schema.columns.iter().position(|c| c.name == column)?;
            return Some(i32::from(schema.attnum_of(at)));
        }
        let at = match cat.composite_types().get(&key) {
            Some(c) => c.fields.iter().position(|(n, _)| n == column)?,
            None => crate::describe::describe_view_key_columns(cat, &key)
                .iter()
                .position(|c| c.name == column)?,
        };
        i32::try_from(at + 1).ok()
    }

    /// What the command did, its objects as they are after it.
    pub(super) fn commands_done(
        &self,
        stmt: &Statement,
        tag: &'static str,
        altered: Option<Address>,
        (before, was): (&Catalog, &Registered),
    ) -> Vec<Done> {
        let now = registered(self.active_catalog(), &classes_told(stmt));
        let object = |tag, at| Done::Object { tag, at };
        let one = |at: Option<Address>| at.map(|at| object(tag, at)).into_iter().collect();
        match stmt {
            Statement::CreateTable(s) => self.table_created(s, before, (was, &now)),
            Statement::CreateIndex(s) => {
                let cat = self.active_catalog();
                let on = self.relation_reached(&s.table);
                let new = made(was, &now, &INDEXES);
                let indexes = sc::catalog_indexes(cat);
                let own = indexes.iter().find(|ix| {
                    new.contains(&(PG_CLASS, ix.oid, 0)) && sc::relation_oid(cat, &ix.table) == on
                });
                one(own.map(|ix| (PG_CLASS, ix.oid, 0)))
            }
            Statement::CreateTrigger(s) => one(self.member_reached(2620, &s.table, &s.name)),
            Statement::CreatePolicy(s) => one(self.member_reached(3256, &s.table, &s.name)),
            Statement::CreateRule(s) => one(self.member_reached(2618, &s.table, &s.name)),
            Statement::AlterPolicy(s) => {
                let name = s.rename_to.as_ref().unwrap_or(&s.name);
                one(self.member_reached(3256, &s.table, name))
            }
            Statement::RenameRule {
                table, new_name, ..
            } => one(self.member_reached(2618, table, new_name)),
            Statement::RenameTrigger {
                table, new_name, ..
            } => one(self.member_reached(2620, table, new_name)),
            Statement::CreateView(s) if made(was, &now, &[OidClass::View]).is_empty() => {
                // the replaced view is listed for its columns and its query
                let at = (s.or_replace).then(|| self.relation_reached(&s.name));
                let at = at.flatten().map(|oid| object(tag, (PG_CLASS, oid, 0)));
                at.iter().chain(&at).cloned().collect()
            }
            Statement::AlterTable(s) => altered.map_or_else(Vec::new, |at| {
                table_altered(s, tag, at, &self.sequences_made(was, &now))
            }),
            Statement::AlterPublication(s)
                if !matches!(s.action, AlterPublicationAction::Options(_)) =>
            {
                let members = [OidClass::PublicationRel, OidClass::PublicationNamespace];
                made(was, &now, &members)
                    .into_iter()
                    .map(|at| object(tag, at))
                    .collect()
            }
            Statement::AlterIndex(s) if matches!(s.target, AlterIndexTarget::Rebuild { .. }) => {
                one(altered)
            }
            Statement::Grant(g) | Statement::Revoke(g) => granted_kind(&g.object)
                .map(|kind| Done::Privileges { tag, kind })
                .into_iter()
                .collect(),
            Statement::AlterDefaultPrivileges(s) => alloc::vec![Done::Privileges {
                tag,
                kind: defaults_kind(s.objects)
            }],
            Statement::Maintain { target, .. } => self.reindexed(target.as_deref(), tag),
            _ => match class_made(stmt) {
                Some(class) => {
                    let new = made(was, &now, &[class]).first().copied();
                    one(new.or_else(|| self.routine_replaced(stmt)))
                }
                None => one(altered),
            },
        }
    }

    /// The indexes `REINDEX target` built again.
    fn reindexed(&self, target: Option<&str>, tag: &'static str) -> Vec<Done> {
        let cat = self.active_catalog();
        let rel = target.and_then(|t| self.relation_reached(t));
        let Some(rel) = rel else {
            return Vec::new();
        };
        sc::catalog_indexes(cat)
            .into_iter()
            .filter(|ix| ix.oid == rel || sc::relation_oid(cat, &ix.table) == Some(rel))
            .map(|ix| Done::Object {
                tag,
                at: (PG_CLASS, ix.oid, 0),
            })
            .collect()
    }

    /// The function or aggregate `CREATE OR REPLACE` replaced, which keeps
    /// its oid.
    fn routine_replaced(&self, stmt: &Statement) -> Option<Address> {
        match stmt {
            Statement::CreateFunction(s) if s.or_replace => {
                let name = self.object_create_key(&s.name).ok()?;
                let mut args = s.args.clone();
                for a in &mut args {
                    if let spg_sql::ast::FunctionArgType::Raw(t) = &a.ty {
                        a.ty = spg_sql::ast::FunctionArgType::Raw(self.signature_type(t).ok()?);
                    }
                }
                let repr = crate::ddl::render_function_args(&args);
                let key = spg_storage::function_signature_key(&name, &repr);
                self.numbered(OidClass::Function, &key)
            }
            Statement::CreateAggregate {
                name,
                or_replace: true,
                args,
                order_by,
                ..
            } => {
                let of = |l: &Option<Vec<String>>| l.clone().unwrap_or_default();
                let key = self.aggregate_key(name, &[of(args), of(order_by)].concat());
                self.numbered(OidClass::Function, &key.ok()??)
            }
            _ => None,
        }
    }
}
