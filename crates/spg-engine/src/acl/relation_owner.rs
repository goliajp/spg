//! Who may change a relation, or what hangs off one (an index, a trigger,
//! a policy, a rule, a column's comment): the owner, a member of the owner
//! role, or a superuser, as on PostgreSQL. Each object is named as that
//! statement's message names it.

use alloc::format;
use alloc::string::String;

use spg_sql::ast::Statement;
use spg_sql::namespace::bare_of;
use spg_storage::NonTableKind;

use crate::role_directory::RoleDirectory;
use crate::{Engine, EngineError};

mod rule_body;

/// A relation found by name: the role that owns it, and how the message
/// names it.
type Found = (String, String);

impl Engine {
    /// The owner check for a statement that changes a relation other than
    /// through `ALTER TABLE` / `DROP TABLE`. A name that finds nothing is
    /// left to the statement's own error; a list is checked in order up to
    /// the first such name, where PostgreSQL stops too.
    pub(super) fn acl_require_relation_owner(&self, stmt: &Statement) -> Result<(), EngineError> {
        let each = |names: &[String], if_exists: bool, find: &dyn Fn(&str) -> Option<Found>| {
            for name in names {
                match find(name) {
                    Some(found) => self.require_found(Some(found))?,
                    None if if_exists => {}
                    None => return Ok(()),
                }
            }
            Ok(())
        };
        match stmt {
            Statement::DropView {
                names, if_exists, ..
            } => each(names, *if_exists, &|n| self.view_found(n)),
            Statement::DropMaterializedView {
                names, if_exists, ..
            } => each(names, *if_exists, &|n| self.matview_found(n)),
            Statement::DropSequence {
                names, if_exists, ..
            } => each(names, *if_exists, &|n| self.sequence_found(n)),
            Statement::DropIndexes {
                names, if_exists, ..
            } => each(names, *if_exists, &|name| {
                let index = crate::ddl::index_drop::named_index(self.active_catalog(), name)?;
                self.owner_of_index(&index, name)
            }),
            Statement::DropIndex {
                name, table: None, ..
            } => self.require_found(self.index_found(name)),
            Statement::AlterIndex(a) => self.require_found(self.index_found(&a.name)),
            Statement::AlterSequence(a) => {
                self.require_found(self.sequence_found(&a.name))?;
                // a rename also needs CREATE where the sequence is
                match self
                    .sequence_found(&a.name)
                    .filter(|_| a.rename_to.is_some())
                {
                    Some(_) => {
                        let cat = self.active_catalog();
                        let key = cat.path_key(&a.name).unwrap_or_else(|| a.name.clone());
                        self.require_schema_create_for(spg_sql::namespace::schema_of(&key), None)
                    }
                    None => Ok(()),
                }
            }
            Statement::DropTrigger { table, .. } | Statement::DropRule { table, .. } => {
                self.require_found(self.table_found("relation", table))
            }
            Statement::RenameTrigger { table, .. } | Statement::RenameRule { table, .. } => {
                self.require_found(self.table_found("table", table))
            }
            Statement::CreatePolicy(p) => self.require_found(self.table_found("table", &p.table)),
            // what the commands name is read before the owner is asked
            Statement::CreateRule(r) => {
                self.check_rule_body(r)?;
                self.require_found(
                    self.table_found("table", &r.table)
                        .or_else(|| self.view_found(&r.table)),
                )
            }
            Statement::DropPolicy(p) => self.require_found(self.table_found("relation", &p.table)),
            Statement::AlterPolicy(p) => self.require_found(self.table_found("table", &p.table)),
            Statement::CommentOn { kind, name, .. } => self.require_found(match kind.as_str() {
                "table" => self.table_found("table", name),
                "view" => self.view_found(name),
                "materialized" => self.matview_found(name),
                "sequence" => self.sequence_found(name),
                "index" => self.index_found(name),
                "column" => name
                    .rsplit_once('.')
                    .and_then(|(table, _)| self.table_found("relation", table)),
                _ => None,
            }),
            _ => self.acl_require_alter_privileges(stmt),
        }
    }

    /// CREATE on the schema a statement makes its object in, then, for
    /// `CREATE OR REPLACE VIEW` (and MySQL's `ALTER VIEW`) over a relation
    /// that is there, being its owner: the replaced view keeps its owner and
    /// reads with the owner's privileges. Nothing there, or a schema that is
    /// not there, is the statement's own business.
    pub(super) fn acl_require_create_or_replace(
        &self,
        stmt: &Statement,
    ) -> Result<(), EngineError> {
        self.acl_require_create(stmt)?;
        let Statement::CreateView(v) = stmt else {
            return Ok(());
        };
        if !v.or_replace || v.temporary {
            return Ok(());
        }
        let Ok(key) = self.active_catalog().function_create_key(&v.name) else {
            return Ok(());
        };
        self.require_found(
            self.view_found(&key)
                .or_else(|| self.matview_found(&key))
                .or_else(|| self.table_found("table", &key)),
        )
    }

    /// What hangs off table `name` (a constraint, a trigger) is changed by
    /// its owner; no table there is left to the caller.
    pub(crate) fn require_table_owner_named(&self, name: &str) -> Result<(), EngineError> {
        self.require_found(self.table_found("relation", name))
    }

    fn require_found(&self, found: Option<Found>) -> Result<(), EngineError> {
        match found {
            Some((owner, what)) if !self.acts_as_owner(&owner) => {
                Err(EngineError::Unsupported(format!("must be owner of {what}")))
            }
            _ => Ok(()),
        }
    }

    fn owner_named(&self, owner: Option<&str>) -> String {
        String::from(RoleDirectory::of(self).owner_name(owner))
    }

    fn table_found(&self, word: &str, name: &str) -> Option<Found> {
        let t = self.active_catalog().get(name)?;
        let owner = String::from(self.table_owner(t.schema()));
        Some((owner, format!("{word} {}", bare_of(name))))
    }

    fn view_found(&self, name: &str) -> Option<Found> {
        let cat = self.active_catalog();
        let key = cat.view_key(name);
        cat.view(&key)?;
        let owner = self.owner_named(cat.object_owner(NonTableKind::View, &key));
        Some((owner, format!("view {}", bare_of(&key))))
    }

    fn matview_found(&self, name: &str) -> Option<Found> {
        let cat = self.active_catalog();
        let t = cat
            .get(name)
            .filter(|_| cat.materialized_views().contains_key(name))?;
        let owner = self.owner_named(t.schema().owner.as_deref());
        Some((owner, format!("materialized view {}", bare_of(name))))
    }

    fn sequence_found(&self, name: &str) -> Option<Found> {
        let cat = self.active_catalog();
        let key = cat.path_key(name).unwrap_or_else(|| String::from(name));
        let def = cat.sequences_all().get(&key)?;
        let owner = self.owner_named(crate::system_catalog::sequence_owner(cat, def));
        Some((owner, format!("sequence {}", bare_of(&key))))
    }

    fn index_found(&self, name: &str) -> Option<Found> {
        let cat = self.active_catalog();
        let index = crate::system_catalog::index_for_key(cat, name)?;
        self.owner_of_index(&index, name)
    }

    fn owner_of_index(
        &self,
        index: &crate::system_catalog::CatalogIndex,
        name: &str,
    ) -> Option<Found> {
        let t = self.active_catalog().get_by_key(&index.table)?;
        let owner = String::from(self.table_owner(t.schema()));
        Some((owner, format!("index {}", bare_of(name))))
    }
}
