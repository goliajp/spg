//! Object identifiers that stay put (FILE_VERSION 108+).
//!
//! PostgreSQL gives an object its OID at creation and never changes it;
//! clients cache them. An object gets its number from a counter in the
//! catalog a transaction works on (a rollback takes its numbers with it,
//! so recovery, replaying commits in order, hands out the same ones).
//!
//! Numbers start at [`NEW_OID_FLOOR`], above every range the classes not
//! yet held here still compute OIDs in. An image from before 108 has its
//! objects numbered by the rule it was written under, so an upgrade moves
//! nothing.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering};

use crate::codec::{Cursor, write_str, write_u32};
use crate::{Catalog, StorageError};

/// The kinds of object that hold an OID here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OidClass {
    /// An enum, a composite type or a domain (`pg_type`), by its key.
    Type,
    /// A composite type's `pg_class` row, by the type's key.
    CompositeRelation,
    /// A user function (`pg_proc`), by its signature key.
    Function,
    /// An enum label (`pg_enum`), by its type's OID and the label, so the
    /// key survives a rename of the type.
    EnumLabel,
    /// A schema `CREATE SCHEMA` made (`pg_namespace`), by name.
    Schema,
    /// An installed extension (`pg_extension`), by name.
    Extension,
    /// A table, by its key (`pg_class`, relkind `r` / `p` / `m`).
    Table,
    /// A view, by its key (`pg_class`, relkind `v`).
    View,
    /// A sequence `CREATE SEQUENCE` made, by its key.
    Sequence,
    /// The sequence a serial column implies, by its table's OID and the
    /// column (see [`Catalog::serial_key`]).
    SerialSequence,
    /// A stored index, by its table's OID and its name (`table-oid/name`).
    Index,
    /// The index PostgreSQL has for a PRIMARY KEY or UNIQUE constraint that
    /// SPG enforces without a stored one, by `table-oid/name`.
    ConstraintIndex,
    /// A partitioned table's index declaration (`ON ONLY`), by
    /// `table-oid/name`.
    IndexDecl,
}

/// The classes whose key begins with a table's OID.
const PER_TABLE: [OidClass; 4] = [
    OidClass::SerialSequence,
    OidClass::Index,
    OidClass::ConstraintIndex,
    OidClass::IndexDecl,
];

/// The first number the counter hands out.
pub const NEW_OID_FLOOR: u32 = 1_000_000;

/// Relations that do not outlive the server — temporary tables and views,
/// a statement's own working tables — number from here, on a counter of
/// the process's own. Recovery does not replay their creation the way it
/// replays DDL, so a number taken from the catalog's counter would move
/// every number handed out after it.
pub const TRANSIENT_OID_FLOOR: u32 = 3_000_000_000;

static NEXT_TRANSIENT: AtomicU32 = AtomicU32::new(TRANSIENT_OID_FLOOR);

const fn tag(class: OidClass) -> u8 {
    match class {
        OidClass::Type => 1,
        OidClass::CompositeRelation => 2,
        OidClass::Function => 3,
        OidClass::EnumLabel => 4,
        OidClass::Schema => 5,
        OidClass::Extension => 6,
        OidClass::Table => 7,
        OidClass::View => 8,
        OidClass::Sequence => 9,
        OidClass::SerialSequence => 10,
        OidClass::Index => 11,
        OidClass::ConstraintIndex => 12,
        OidClass::IndexDecl => 13,
    }
}

fn class_of(tag: u8) -> Result<OidClass, StorageError> {
    match tag {
        1 => Ok(OidClass::Type),
        2 => Ok(OidClass::CompositeRelation),
        3 => Ok(OidClass::Function),
        4 => Ok(OidClass::EnumLabel),
        5 => Ok(OidClass::Schema),
        6 => Ok(OidClass::Extension),
        7 => Ok(OidClass::Table),
        8 => Ok(OidClass::View),
        9 => Ok(OidClass::Sequence),
        10 => Ok(OidClass::SerialSequence),
        11 => Ok(OidClass::Index),
        12 => Ok(OidClass::ConstraintIndex),
        13 => Ok(OidClass::IndexDecl),
        t => Err(StorageError::Corrupt(alloc::format!(
            "unknown OID class {t}"
        ))),
    }
}

/// `key` with the parent number it embeds moved to the parent's new one,
/// for the classes whose key carries one (an enum label's is
/// `type-oid/label`, a serial column's sequence's `table-oid/column`).
pub(crate) fn with_parent_renumbered(
    class: OidClass,
    key: String,
    renumbered: &BTreeMap<u32, u32>,
) -> String {
    if class != OidClass::EnumLabel && !PER_TABLE.contains(&class) {
        return key;
    }
    let moved = key
        .split_once('/')
        .and_then(|(parent, label)| Some((renumbered.get(&parent.parse::<u32>().ok()?)?, label)));
    match moved {
        Some((parent, label)) => alloc::format!("{parent}/{label}"),
        None => key,
    }
}

impl Catalog {
    /// The OID of the object of `class` keyed `key`.
    #[must_use]
    pub fn oid_of(&self, class: OidClass, key: &str) -> Option<u32> {
        self.oids.get(&(class, String::from(key))).copied()
    }

    /// The object of `class` an OID names. OIDs are unique within a class;
    /// a database from before 108 can hold a schema and an extension that
    /// share one.
    #[must_use]
    pub fn object_for_oid(&self, class: OidClass, oid: u32) -> Option<&str> {
        self.oids
            .iter()
            .find(|((c, _), o)| *c == class && **o == oid)
            .map(|((_, key), _)| key.as_str())
    }

    /// The registry key of label `label` of enum type `type_key`.
    #[must_use]
    pub fn enum_label_key(&self, type_key: &str, label: &str) -> String {
        let type_oid = self
            .oid_of(OidClass::Type, type_key)
            .expect("every enum type is given an OID when created");
        alloc::format!("{type_oid}/{label}")
    }

    pub(crate) fn assign_oid(&mut self, class: OidClass, key: &str) -> u32 {
        let oid = self.next_oid.max(NEW_OID_FLOOR);
        self.next_oid = oid + 1;
        self.oids.make_mut().insert((class, String::from(key)), oid);
        oid
    }

    /// A relation's number: from the process's counter for a temporary
    /// one, the catalog's otherwise.
    pub(crate) fn assign_relation_oid(&mut self, class: OidClass, key: &str) -> u32 {
        if spg_sql::namespace::bare_of(key).starts_with(Self::TEMP_NAME_MARKER) {
            self.assign_transient_oid(class, key)
        } else {
            self.assign_oid(class, key)
        }
    }

    pub(crate) fn assign_transient_oid(&mut self, class: OidClass, key: &str) -> u32 {
        let oid = NEXT_TRANSIENT.fetch_add(1, Ordering::Relaxed);
        self.oids.make_mut().insert((class, String::from(key)), oid);
        oid
    }

    /// Make the registry's entries of `classes` exactly `wanted`: an entry
    /// missing takes a number (from the process's range when its flag says
    /// the object is temporary), one no longer wanted is forgotten.
    pub fn sync_oids(&mut self, classes: &[OidClass], wanted: &[(OidClass, String, bool)]) {
        let keep: alloc::collections::BTreeSet<(OidClass, &str)> =
            wanted.iter().map(|(c, k, _)| (*c, k.as_str())).collect();
        self.oids
            .make_mut()
            .retain(|(c, k), _| !classes.contains(c) || keep.contains(&(*c, k.as_str())));
        self.prune_comments();
        for (class, key, transient) in wanted {
            if self.oid_of(*class, key).is_some() {
                continue;
            }
            if *transient {
                self.assign_transient_oid(*class, key);
            } else {
                self.assign_oid(*class, key);
            }
        }
    }

    /// Put the numbers an older image's binary gave into the registry, for
    /// the classes the engine numbers (see [`Self::renumber_legacy`]).
    pub fn set_legacy_numbers(&mut self, numbered: Vec<((OidClass, String), u32)>) {
        self.oids.make_mut().extend(numbered);
    }

    /// Recovery rebuilt this catalog from the log alone, and an older
    /// release wrote that log: number it by that release's rule.
    pub fn mark_legacy_numbered(&mut self) {
        self.legacy_oids = true;
    }

    /// Whether this catalog was read from an image from before 108 and
    /// not yet renumbered.
    #[must_use]
    pub const fn has_legacy_numbers(&self) -> bool {
        self.legacy_oids
    }

    /// An object of `table_key` keyed by name (an index, a constraint's
    /// index) was renamed; it keeps its OID and its size estimate.
    pub fn move_table_child_oid(&mut self, class: OidClass, table_key: &str, old: &str, new: &str) {
        let Some(table) = self.oid_of(OidClass::Table, table_key) else {
            return;
        };
        if let Some(t) = self.get_by_key_mut(table_key) {
            let sizes = &mut t.estimates_mut().indexes;
            if let Some(size) = sizes.remove(old) {
                sizes.insert(new.into(), size);
            }
        }
        self.move_oid(
            class,
            &alloc::format!("{table}/{old}"),
            &alloc::format!("{table}/{new}"),
        );
    }

    /// Take the table keyed `key` as `from` holds it now, with its OID and
    /// every OID filed under it. For a transaction's copy of the database,
    /// when a statement is about to change a table the transaction has not
    /// written: the copy was taken before others committed changes to it.
    pub fn adopt_table_from(&mut self, from: &Catalog, key: &str) {
        let Some(table) = from.table_arc_by_key(key) else {
            return;
        };
        if !self.set_table_arc_by_key(key, table.clone()) {
            self.install_table(key, (*table).clone());
        }
        let Some(table_oid) = from.oid_of(OidClass::Table, key) else {
            return;
        };
        let prefix = alloc::format!("{table_oid}/");
        let adopted: Vec<((OidClass, String), u32)> = from
            .oids
            .iter()
            .filter(|((c, k), _)| {
                (*c == OidClass::Table && k == key)
                    || (PER_TABLE.contains(c) && k.starts_with(&prefix))
            })
            .map(|(k, o)| (k.clone(), *o))
            .collect();
        self.oids.make_mut().extend(adopted);
    }

    /// Forget every per-table entry of the table numbered `table_oid`.
    pub(crate) fn forget_table_children(&mut self, table_oid: u32) {
        let prefix = alloc::format!("{table_oid}/");
        self.oids
            .make_mut()
            .retain(|(c, k), _| !PER_TABLE.contains(c) || !k.starts_with(&prefix));
        self.prune_comments();
    }

    pub(crate) fn forget_oid(&mut self, class: OidClass, key: &str) {
        self.oids.make_mut().remove(&(class, String::from(key)));
        self.prune_comments();
    }

    pub(crate) fn move_oid(&mut self, class: OidClass, old: &str, new: &str) {
        if let Some(oid) = self.oids.make_mut().remove(&(class, String::from(old))) {
            self.oids.make_mut().insert((class, String::from(new)), oid);
        }
    }

    /// Number the objects of an image from before 108 the way that image's
    /// binary did, each class in key order: enums from 50,001, composite
    /// types from 54,001 (their `pg_class` rows from 56,001), domains from
    /// 58,001, enum labels from 60,001 (type by type, in label order),
    /// functions from 400,001, schemas and extensions each from 700,000,
    /// tables from 16,384 in the order they are stored, views from 32,768,
    /// sequences from 300,001.
    /// Recovery then replays that binary's WAL on top, so it asks again
    /// once replay is done: see [`Self::renumber_legacy`].
    pub(crate) fn number_legacy(&mut self) {
        fn from<'a>(
            oids: &mut BTreeMap<(OidClass, String), u32>,
            class: OidClass,
            base: u32,
            keys: impl Iterator<Item = &'a String>,
        ) {
            for (oid, key) in (base..).zip(keys) {
                oids.insert((class, key.clone()), oid);
            }
        }
        let mut oids = BTreeMap::new();
        from(&mut oids, OidClass::Type, 50_001, self.enum_types.keys());
        from(
            &mut oids,
            OidClass::Type,
            54_001,
            self.composite_types.keys(),
        );
        from(
            &mut oids,
            OidClass::CompositeRelation,
            56_001,
            self.composite_types.keys(),
        );
        from(&mut oids, OidClass::Type, 58_001, self.domain_types.keys());
        let labels: Vec<String> = self
            .enum_types
            .iter()
            .flat_map(|(key, def)| {
                let type_oid = oids[&(OidClass::Type, key.clone())];
                def.labels
                    .iter()
                    .map(move |l| alloc::format!("{type_oid}/{l}"))
            })
            .collect();
        from(&mut oids, OidClass::EnumLabel, 60_001, labels.iter());
        from(
            &mut oids,
            OidClass::Function,
            400_001,
            self.functions_in_v110_order().iter(),
        );
        from(&mut oids, OidClass::Schema, 700_000, self.schemas.iter());
        from(
            &mut oids,
            OidClass::Extension,
            700_000,
            self.extensions.keys(),
        );
        let tables: Vec<String> = self.tables.iter().map(|t| t.schema.name.clone()).collect();
        from(&mut oids, OidClass::Table, 16_384, tables.iter());
        from(&mut oids, OidClass::View, 32_768, self.views.keys());
        // Sequences from 300,001: the ones CREATE SEQUENCE made in key
        // order, then those serial columns imply, table by table.
        let explicit = self.sequences.len();
        from(
            &mut oids,
            OidClass::Sequence,
            300_001,
            self.sequences.keys(),
        );
        let mut serials: Vec<String> = Vec::new();
        for t in &self.tables {
            let table = &t.schema.name;
            let table_oid = oids[&(OidClass::Table, table.clone())];
            for c in &t.schema.columns {
                let implied = alloc::format!("{table}_{}_seq", c.name);
                if c.auto_increment
                    && c.default_text.is_none()
                    && !self.sequences.contains_key(&implied)
                {
                    serials.push(alloc::format!("{table_oid}/{}", c.name));
                }
            }
        }
        let after = 300_001 + u32::try_from(explicit).expect("≤ 4G sequences");
        from(&mut oids, OidClass::SerialSequence, after, serials.iter());
        *self.oids.make_mut() = oids;
        self.next_oid = self.next_oid.max(NEW_OID_FLOOR);
        self.legacy_oids = true;
    }

    /// After recovering an image from before 108 and the WAL its binary
    /// wrote: number every object as that binary would now report it, so
    /// the upgrade moves nothing. `true` when it did — the caller then
    /// writes a snapshot, so the numbers are this image's from here on.
    pub fn renumber_legacy(&mut self) -> bool {
        if !self.legacy_oids {
            return false;
        }
        self.number_legacy();
        self.legacy_oids = false;
        true
    }

    /// Layout: `[u32 next][u32 n]([u8 class][str key][u32 oid] × n)`.
    pub(crate) fn write_oids(&self, out: &mut Vec<u8>) {
        write_u32(out, self.next_oid);
        write_u32(out, u32::try_from(self.oids.len()).expect("≤ 4G objects"));
        for ((class, key), oid) in self.oids.iter() {
            out.push(tag(*class));
            write_str(out, key);
            write_u32(out, *oid);
        }
    }

    pub(crate) fn read_oids(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        self.next_oid = cur.read_u32()?;
        let n = cur.read_u32()? as usize;
        let mut oids = BTreeMap::new();
        for _ in 0..n {
            let class = class_of(cur.read_u8()?)?;
            let key = cur.read_str()?;
            oids.insert((class, key), cur.read_u32()?);
        }
        // A temporary relation written into this image keeps its number;
        // this process's own counter must not hand it out again.
        if let Some(max) = oids
            .values()
            .copied()
            .filter(|o| *o >= TRANSIENT_OID_FLOOR)
            .max()
        {
            NEXT_TRANSIENT.fetch_max(max + 1, Ordering::Relaxed);
        }
        *self.oids.make_mut() = oids;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use alloc::string::String;
    use alloc::vec::Vec;

    use super::{NEW_OID_FLOOR, OidClass};
    use crate::{Catalog, CompositeDef, EnumDef};

    fn enum_def(name: &str) -> EnumDef {
        EnumDef {
            name: String::from(name),
            labels: Vec::new(),
        }
    }

    #[test]
    fn an_old_image_keeps_the_numbers_its_binary_gave() {
        let mut c = Catalog::new();
        c.create_enum_type(enum_def("eb")).unwrap();
        c.create_enum_type(enum_def("ea")).unwrap();
        c.create_composite_type(CompositeDef {
            name: String::from("cz"),
            fields: Vec::new(),
            field_user_types: Vec::new(),
        })
        .unwrap();
        c.number_legacy();
        assert_eq!(c.oid_of(OidClass::Type, "ea"), Some(50_001));
        assert_eq!(c.oid_of(OidClass::Type, "eb"), Some(50_002));
        assert_eq!(c.oid_of(OidClass::Type, "cz"), Some(54_001));
        assert_eq!(c.oid_of(OidClass::CompositeRelation, "cz"), Some(56_001));
        // Recovery replays that binary's WAL, whose types take counter
        // numbers; once it is done they are numbered the old way too.
        c.create_enum_type(enum_def("aa")).unwrap();
        assert!(c.oid_of(OidClass::Type, "aa").unwrap() >= NEW_OID_FLOOR);
        assert!(c.renumber_legacy());
        assert_eq!(c.oid_of(OidClass::Type, "aa"), Some(50_001));
        assert_eq!(c.oid_of(OidClass::Type, "eb"), Some(50_003));
        assert!(!c.renumber_legacy(), "only once");
    }

    #[test]
    fn two_commits_from_one_start_get_different_numbers() {
        let start = Catalog::new();
        let mut first = start.clone();
        first.create_enum_type(enum_def("t2")).unwrap();
        let mut second = start.clone();
        second.create_enum_type(enum_def("t1")).unwrap();
        // `first` commits, then `second` merges onto it.
        second.merge_registries_from(&first, &start);
        assert_eq!(second.oid_of(OidClass::Type, "t2"), Some(NEW_OID_FLOOR));
        assert_eq!(second.oid_of(OidClass::Type, "t1"), Some(NEW_OID_FLOOR + 1));
        second.create_enum_type(enum_def("t3")).unwrap();
        assert_eq!(second.oid_of(OidClass::Type, "t3"), Some(NEW_OID_FLOOR + 2));
    }
}
