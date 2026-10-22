//! Logical-replication publications (`pg_publication`) and their members:
//! the tables (`pg_publication_rel`) and schemas
//! (`pg_publication_namespace`) each lists. A member names its table by
//! key and its columns by name, and goes when the table or schema does.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{Catalog, NonTableKind, OidClass};

mod codec;

/// One publication.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicationDef {
    pub name: String,
    pub all_tables: bool,
    /// `FOR ALL TABLES EXCEPT`, an SPG extension: table keys.
    pub except: Vec<String>,
    pub tables: Vec<PublishedTable>,
    pub schemas: Vec<String>,
    pub publish: PublishedActions,
    pub via_root: bool,
    /// `publish_generated_columns = stored`.
    pub stored_generated: bool,
}

/// A table a publication lists, with its column list and row filter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedTable {
    pub table: String,
    pub columns: Option<Vec<String>>,
    /// The row filter's source, as a CHECK predicate is stored.
    pub filter: Option<String>,
}

/// The `publish` option: which changes are published.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)] // one flag per pg_publication column
pub struct PublishedActions {
    pub insert: bool,
    pub update: bool,
    pub delete: bool,
    pub truncate: bool,
}

impl PublishedActions {
    pub const ALL: Self = Self {
        insert: true,
        update: true,
        delete: true,
        truncate: true,
    };
}

impl PublicationDef {
    /// A publication of nothing, publishing every kind of change.
    #[must_use]
    pub fn new(name: String) -> Self {
        Self {
            name,
            all_tables: false,
            except: Vec::new(),
            tables: Vec::new(),
            schemas: Vec::new(),
            publish: PublishedActions::ALL,
            via_root: false,
            stored_generated: false,
        }
    }
}

fn member_key(publication: &str, member: &str) -> String {
    alloc::format!("{publication}\u{1}{member}")
}

impl Catalog {
    /// The session database's publications, each under its own name.
    #[must_use]
    pub fn publications(&self) -> Vec<PublicationDef> {
        (self.publications.iter())
            .filter_map(|p| self.as_local(p))
            .collect()
    }

    #[must_use]
    pub fn publication(&self, name: &str) -> Option<PublicationDef> {
        let key = self.db_local_key(name);
        (self.publications.iter())
            .find(|p| p.name == key)
            .and_then(|p| self.as_local(p))
    }

    /// `p` as the session's database names it; `None` for another's.
    fn as_local(&self, p: &PublicationDef) -> Option<PublicationDef> {
        let name = String::from(self.local_name(&p.name)?);
        Some(PublicationDef { name, ..p.clone() })
    }

    fn stored_at(&self, name: &str) -> Option<usize> {
        let key = self.db_local_key(name);
        self.publications.iter().position(|p| p.name == key)
    }

    /// The number of the session database's publication `name`.
    #[must_use]
    pub fn publication_oid(&self, name: &str) -> Option<u32> {
        self.oid_of(OidClass::Publication, self.db_local_key(name).as_ref())
    }

    /// The owner of the session database's publication `name`.
    #[must_use]
    pub fn publication_owner(&self, name: &str) -> Option<&str> {
        self.object_owner(NonTableKind::Publication, self.db_local_key(name).as_ref())
    }

    pub fn set_publication_owner(&mut self, name: &str, role: &str) {
        let key = self.db_local_key(name).into_owned();
        self.set_object_owner(NonTableKind::Publication, &key, role);
    }

    /// The `pg_publication_rel` OID of `table` in `publication`.
    #[must_use]
    pub fn published_table_oid(&self, publication: &str, table: &str) -> Option<u32> {
        let key = member_key(&self.db_local_key(publication), table);
        self.oid_of(OidClass::PublicationRel, &key)
    }

    /// The `pg_publication_namespace` OID of `schema` in `publication`.
    #[must_use]
    pub fn published_schema_oid(&self, publication: &str, schema: &str) -> Option<u32> {
        let key = member_key(&self.db_local_key(publication), schema);
        self.oid_of(OidClass::PublicationNamespace, &key)
    }

    /// False when the name is taken.
    pub fn create_publication(&mut self, mut def: PublicationDef) -> bool {
        if self.stored_at(&def.name).is_some() {
            return false;
        }
        def.name = self.db_local_key(&def.name).into_owned();
        self.assign_oid(OidClass::Publication, &def.name);
        self.number_members(&def);
        self.publications.make_mut().push(def);
        true
    }

    /// Replace the publication of `def`'s name: members it no longer lists
    /// give up their OIDs, new ones are given one.
    pub fn set_publication(&mut self, mut def: PublicationDef) {
        let Some(at) = self.stored_at(&def.name) else {
            return;
        };
        def.name = self.db_local_key(&def.name).into_owned();
        let old = self.publications[at].clone();
        for t in old
            .tables
            .iter()
            .filter(|t| !def.tables.iter().any(|n| n.table == t.table))
        {
            self.forget_oid(OidClass::PublicationRel, &member_key(&def.name, &t.table));
        }
        for s in old.schemas.iter().filter(|s| !def.schemas.contains(s)) {
            self.forget_oid(OidClass::PublicationNamespace, &member_key(&def.name, s));
        }
        self.number_members(&def);
        self.publications.make_mut()[at] = def;
    }

    fn number_members(&mut self, def: &PublicationDef) {
        for t in &def.tables {
            let key = member_key(&def.name, &t.table);
            if self.oid_of(OidClass::PublicationRel, &key).is_none() {
                self.assign_oid(OidClass::PublicationRel, &key);
            }
        }
        for s in &def.schemas {
            let key = member_key(&def.name, s);
            if self.oid_of(OidClass::PublicationNamespace, &key).is_none() {
                self.assign_oid(OidClass::PublicationNamespace, &key);
            }
        }
    }

    pub fn drop_publication(&mut self, name: &str) -> bool {
        let Some(at) = self.stored_at(name) else {
            return false;
        };
        self.forget_publication_at(at);
        true
    }

    /// The publication stored at `at` goes, with its owner and the numbers
    /// of it and its members.
    fn forget_publication_at(&mut self, at: usize) {
        let def = self.publications.make_mut().remove(at);
        let name = &def.name;
        for t in &def.tables {
            self.forget_oid(OidClass::PublicationRel, &member_key(name, &t.table));
        }
        for s in &def.schemas {
            self.forget_oid(OidClass::PublicationNamespace, &member_key(name, s));
        }
        self.forget_oid(OidClass::Publication, name);
        self.clear_object_owner(NonTableKind::Publication, name);
    }

    /// The publication stored at `at`, now kept under `to`, with its owner
    /// and the numbers of it and its members.
    fn move_publication_at(&mut self, at: usize, to: String) {
        let def = &mut self.publications.make_mut()[at];
        let from = core::mem::replace(&mut def.name, to.clone());
        let members: Vec<(OidClass, String)> = (def.tables.iter())
            .map(|t| (OidClass::PublicationRel, t.table.clone()))
            .chain((def.schemas.iter()).map(|s| (OidClass::PublicationNamespace, s.clone())))
            .collect();
        self.move_oid(OidClass::Publication, &from, &to);
        for (class, m) in &members {
            self.move_oid(*class, &member_key(&from, m), &member_key(&to, m));
        }
        if let Some(owner) = self.object_owner(NonTableKind::Publication, &from) {
            let owner = String::from(owner);
            self.clear_object_owner(NonTableKind::Publication, &from);
            self.set_object_owner(NonTableKind::Publication, &to, &owner);
        }
    }

    /// False when `old` is absent or `new` taken.
    pub fn rename_publication(&mut self, old: &str, new: &str) -> bool {
        if self.stored_at(new).is_some() {
            return false;
        }
        let Some(at) = self.stored_at(old) else {
            return false;
        };
        let to = self.db_local_key(new).into_owned();
        self.move_publication_at(at, to);
        true
    }

    /// `table` is gone: no publication lists or excepts it.
    pub(crate) fn forget_published_table(&mut self, table: &str) {
        let named = |p: &PublicationDef| {
            p.tables.iter().any(|t| t.table == table) || p.except.iter().any(|t| t == table)
        };
        if !self.publications.iter().any(named) {
            return;
        }
        let mut gone = Vec::new();
        for p in self.publications.make_mut().iter_mut() {
            if p.tables.iter().any(|t| t.table == table) {
                gone.push(member_key(&p.name, table));
            }
            p.tables.retain(|t| t.table != table);
            p.except.retain(|t| t != table);
        }
        for key in gone {
            self.forget_oid(OidClass::PublicationRel, &key);
        }
    }

    pub(crate) fn rename_published_table(&mut self, old: &str, new: &str) {
        let named = |p: &PublicationDef| {
            p.tables.iter().any(|t| t.table == old) || p.except.iter().any(|t| t == old)
        };
        if !self.publications.iter().any(named) {
            return;
        }
        let mut moved = Vec::new();
        for p in self.publications.make_mut().iter_mut() {
            for t in p.tables.iter_mut().filter(|t| t.table == old) {
                t.table = String::from(new);
                moved.push(p.name.clone());
            }
            for t in p.except.iter_mut().filter(|t| *t == old) {
                *t = String::from(new);
            }
        }
        for p in moved {
            let (from, to) = (member_key(&p, old), member_key(&p, new));
            self.move_oid(OidClass::PublicationRel, &from, &to);
        }
    }

    /// `schema` is gone: no publication lists it.
    pub(crate) fn forget_published_schema(&mut self, schema: &str) {
        if !self
            .publications
            .iter()
            .any(|p| p.schemas.iter().any(|s| s == schema))
        {
            return;
        }
        let mut gone = Vec::new();
        let here = self.names().database.clone();
        let in_db = |p: &PublicationDef| {
            p.name.split_once(spg_sql::namespace::SEP).map(|(d, _)| d) == here.as_deref()
        };
        for p in self.publications.make_mut().iter_mut().filter(|p| in_db(p)) {
            if p.schemas.iter().any(|s| s == schema) {
                gone.push(member_key(&p.name, schema));
            }
            p.schemas.retain(|s| s != schema);
        }
        for key in gone {
            self.forget_oid(OidClass::PublicationNamespace, &key);
        }
    }

    pub(crate) fn rename_published_schema(&mut self, old: &str, new: &str) {
        if !self
            .publications
            .iter()
            .any(|p| p.schemas.iter().any(|s| s == old))
        {
            return;
        }
        let mut moved = Vec::new();
        let here = self.names().database.clone();
        let in_db = |p: &PublicationDef| {
            p.name.split_once(spg_sql::namespace::SEP).map(|(d, _)| d) == here.as_deref()
        };
        for p in self.publications.make_mut().iter_mut().filter(|p| in_db(p)) {
            for s in p.schemas.iter_mut().filter(|s| *s == old) {
                *s = String::from(new);
                moved.push(p.name.clone());
            }
        }
        for p in moved {
            let (from, to) = (member_key(&p, old), member_key(&p, new));
            self.move_oid(OidClass::PublicationNamespace, &from, &to);
        }
    }

    /// A dropped database's publications (names starting `prefix`).
    pub(crate) fn forget_database_publications(&mut self, prefix: &str) {
        while let Some(at) = (self.publications.iter()).position(|p| p.name.starts_with(prefix)) {
            self.forget_publication_at(at);
        }
    }

    /// A renamed database's publications, from names starting `old` to `new`.
    pub(crate) fn move_database_publications(&mut self, old: &str, new: &str) {
        let ats: Vec<usize> = (self.publications.iter().enumerate())
            .filter(|(_, p)| p.name.starts_with(old))
            .map(|(at, _)| at)
            .collect();
        for at in ats {
            let to = alloc::format!("{new}{}", &self.publications[at].name[old.len()..]);
            self.move_publication_at(at, to);
        }
    }
}
