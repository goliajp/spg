//! Logical-replication publications (`pg_publication`) and their members:
//! the tables (`pg_publication_rel`) and schemas
//! (`pg_publication_namespace`) each lists. A member names its table by
//! key and its columns by name, and goes when the table or schema does.

use alloc::string::String;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_u16, write_u32};
use crate::{Catalog, OidClass, StorageError};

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
    #[must_use]
    pub fn publications(&self) -> &[PublicationDef] {
        &self.publications
    }

    #[must_use]
    pub fn publication(&self, name: &str) -> Option<&PublicationDef> {
        self.publications.iter().find(|p| p.name == name)
    }

    /// The `pg_publication_rel` OID of `table` in `publication`.
    #[must_use]
    pub fn published_table_oid(&self, publication: &str, table: &str) -> Option<u32> {
        self.oid_of(OidClass::PublicationRel, &member_key(publication, table))
    }

    /// The `pg_publication_namespace` OID of `schema` in `publication`.
    #[must_use]
    pub fn published_schema_oid(&self, publication: &str, schema: &str) -> Option<u32> {
        self.oid_of(
            OidClass::PublicationNamespace,
            &member_key(publication, schema),
        )
    }

    /// False when the name is taken.
    pub fn create_publication(&mut self, def: PublicationDef) -> bool {
        if self.publication(&def.name).is_some() {
            return false;
        }
        self.assign_oid(OidClass::Publication, &def.name);
        self.number_members(&def);
        self.publications.make_mut().push(def);
        true
    }

    /// Replace the publication of `def`'s name: members it no longer lists
    /// give up their OIDs, new ones are given one.
    pub fn set_publication(&mut self, def: PublicationDef) {
        let Some(at) = self.publications.iter().position(|p| p.name == def.name) else {
            return;
        };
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
        let Some(at) = self.publications.iter().position(|p| p.name == name) else {
            return false;
        };
        let def = self.publications.make_mut().remove(at);
        for t in &def.tables {
            self.forget_oid(OidClass::PublicationRel, &member_key(name, &t.table));
        }
        for s in &def.schemas {
            self.forget_oid(OidClass::PublicationNamespace, &member_key(name, s));
        }
        self.forget_oid(OidClass::Publication, name);
        true
    }

    /// False when `old` is absent or `new` taken.
    pub fn rename_publication(&mut self, old: &str, new: &str) -> bool {
        if self.publication(new).is_some() {
            return false;
        }
        let Some(at) = self.publications.iter().position(|p| p.name == old) else {
            return false;
        };
        let def = &mut self.publications.make_mut()[at];
        def.name = String::from(new);
        let (tables, schemas): (Vec<String>, Vec<String>) = (
            def.tables.iter().map(|t| t.table.clone()).collect(),
            def.schemas.clone(),
        );
        self.move_oid(OidClass::Publication, old, new);
        for t in &tables {
            self.move_oid(
                OidClass::PublicationRel,
                &member_key(old, t),
                &member_key(new, t),
            );
        }
        for s in &schemas {
            let (from, to) = (member_key(old, s), member_key(new, s));
            self.move_oid(OidClass::PublicationNamespace, &from, &to);
        }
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
        for p in self.publications.make_mut().iter_mut() {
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
        for p in self.publications.make_mut().iter_mut() {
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

    /// Layout: `[u32 n]`, then per publication `[str name][u8 flags][u16
    /// e]([str table] × e)[u16 t]([str table][u8 has cols]([u16 c]([str
    /// col] × c))?[u8 has filter]([str filter])? × t)[u16 s]([str schema] ×
    /// s)`; the flags are all tables, insert, update, delete, truncate, via
    /// root and stored generated columns, from the low bit.
    pub(crate) fn write_publications(&self, out: &mut Vec<u8>) {
        let n16 = |n: usize| u16::try_from(n).expect("≤ 65k members");
        write_u32(
            out,
            u32::try_from(self.publications.len()).expect("≤ 4G publications"),
        );
        for p in self.publications.iter() {
            write_str(out, &p.name);
            let a = p.publish;
            let flags = [
                p.all_tables,
                a.insert,
                a.update,
                a.delete,
                a.truncate,
                p.via_root,
                p.stored_generated,
            ];
            out.push(
                flags
                    .iter()
                    .rev()
                    .fold(0u8, |acc, &b| (acc << 1) | u8::from(b)),
            );
            write_u16(out, n16(p.except.len()));
            for t in &p.except {
                write_str(out, t);
            }
            write_u16(out, n16(p.tables.len()));
            for t in &p.tables {
                write_str(out, &t.table);
                match &t.columns {
                    Some(cols) => {
                        out.push(1);
                        write_u16(out, n16(cols.len()));
                        for c in cols {
                            write_str(out, c);
                        }
                    }
                    None => out.push(0),
                }
                match &t.filter {
                    Some(f) => {
                        out.push(1);
                        write_str(out, f);
                    }
                    None => out.push(0),
                }
            }
            write_u16(out, n16(p.schemas.len()));
            for s in &p.schemas {
                write_str(out, s);
            }
        }
    }

    pub(crate) fn read_publications(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        let list = self.publications.make_mut();
        for _ in 0..cur.read_u32()? {
            let name = cur.read_str()?;
            let flags = cur.read_u8()?;
            let bit = |i: u8| flags & (1 << i) != 0;
            let except = (0..cur.read_u16()?)
                .map(|_| cur.read_str())
                .collect::<Result<_, _>>()?;
            let mut tables = Vec::new();
            for _ in 0..cur.read_u16()? {
                let table = cur.read_str()?;
                let columns = match cur.read_u8()? {
                    0 => None,
                    _ => Some(
                        (0..cur.read_u16()?)
                            .map(|_| cur.read_str())
                            .collect::<Result<_, _>>()?,
                    ),
                };
                let filter = match cur.read_u8()? {
                    0 => None,
                    _ => Some(cur.read_str()?),
                };
                tables.push(PublishedTable {
                    table,
                    columns,
                    filter,
                });
            }
            let schemas = (0..cur.read_u16()?)
                .map(|_| cur.read_str())
                .collect::<Result<_, _>>()?;
            list.push(PublicationDef {
                name,
                all_tables: bit(0),
                except,
                tables,
                schemas,
                publish: PublishedActions {
                    insert: bit(1),
                    update: bit(2),
                    delete: bit(3),
                    truncate: bit(4),
                },
                via_root: bit(5),
                stored_generated: bit(6),
            });
        }
        Ok(())
    }
}
