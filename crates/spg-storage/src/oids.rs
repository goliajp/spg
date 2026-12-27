//! Object identifiers that stay put (FILE_VERSION 108+).
//!
//! An object gets its OID at creation from a counter in the catalog its transaction works
//! on, and keeps it (a rollback takes its numbers back, so recovery hands out the same
//! ones). Numbers start at [`NEW_OID_FLOOR`]; an image from before 108 keeps its numbers.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering};

use crate::codec::{Cursor, write_str, write_u32};
use crate::{Catalog, StorageError};

/// The kinds of object that hold an OID here; the discriminant is the registry's tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum OidClass {
    /// An enum, a composite type or a domain (`pg_type`), by its key.
    Type = 1,
    /// A composite type's `pg_class` row, by the type's key.
    CompositeRelation,
    /// A user function (`pg_proc`), by its signature key.
    Function,
    /// An enum label (`pg_enum`), by its type's OID and the label.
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
    /// A serial column's sequence, by [`Catalog::serial_key`].
    SerialSequence,
    /// A stored index, by its table's OID and its name (`table-oid/name`).
    Index,
    /// A key constraint's index where none is stored, by `table-oid/name`.
    ConstraintIndex,
    /// A partitioned table's `ON ONLY` index, by `table-oid/name`.
    IndexDecl,
    /// An encoding conversion (`pg_conversion`), by its key.
    Conversion,
    /// A collation (`pg_collation`), by its key.
    Collation,
    /// A text search configuration (`pg_ts_config`), by its key.
    TsConfig,
    /// A default-privileges row (`pg_default_acl`), by role, schema and kind.
    DefaultAcl,
    /// An extended statistics object (`pg_statistic_ext`), by its key.
    StatisticsExt,
    /// A user type's array type (`pg_type`), by the element type's key.
    ArrayType,
    /// A database `CREATE DATABASE` made, by its name.
    Database,
    /// A user cast (`pg_cast`), by [`crate::cast_key`].
    Cast,
    /// A user operator (`pg_operator`), by [`crate::operator_oid_key`].
    Operator,
    /// An event trigger (`pg_event_trigger`), by name.
    EventTrigger,
    /// A text search dictionary (`pg_ts_dict`), by its key.
    TsDict,
    /// A parameter's `pg_parameter_acl` row, by its lower-case name.
    ParameterAcl,
    /// A publication (`pg_publication`), by name.
    Publication,
    /// A table a publication lists (`pg_publication_rel`).
    PublicationRel,
    /// A schema a publication lists (`pg_publication_namespace`).
    PublicationNamespace,
    /// A trigger (`pg_trigger`), by `table-oid/name`; a foreign key's
    /// internal ones by `table-oid/constraint/n`, `n` its [`crate::RI_TRIGGERS`] index.
    Trigger,
    /// A constraint (`pg_constraint`), by `table-oid/name`, a domain's by `dtype-oid/name`.
    Constraint,
    /// A table's or view's row type (`pg_type`), by the relation's key.
    RowType,
}

/// The classes whose key begins with a table's OID.
#[rustfmt::skip]
const PER_TABLE: [OidClass; 6] = [
    OidClass::SerialSequence, OidClass::Index, OidClass::ConstraintIndex, OidClass::IndexDecl,
    OidClass::Trigger, OidClass::Constraint,
];

/// The first number the counter hands out.
pub const NEW_OID_FLOOR: u32 = 1_000_000;

/// Where relations that do not outlive the server number from, on the process's counter.
pub const TRANSIENT_OID_FLOOR: u32 = 3_000_000_000;

static NEXT_TRANSIENT: AtomicU32 = AtomicU32::new(TRANSIENT_OID_FLOOR);

const fn tag(class: OidClass) -> u8 {
    class as u8
}

/// Every class, in tag order from 1.
#[rustfmt::skip]
const CLASSES: [OidClass; 31] = [
    OidClass::Type, OidClass::CompositeRelation, OidClass::Function, OidClass::EnumLabel,
    OidClass::Schema, OidClass::Extension, OidClass::Table, OidClass::View, OidClass::Sequence,
    OidClass::SerialSequence, OidClass::Index, OidClass::ConstraintIndex, OidClass::IndexDecl,
    OidClass::Conversion, OidClass::Collation, OidClass::TsConfig, OidClass::DefaultAcl,
    OidClass::StatisticsExt, OidClass::ArrayType, OidClass::Database, OidClass::Cast,
    OidClass::Operator, OidClass::EventTrigger, OidClass::TsDict, OidClass::ParameterAcl,
    OidClass::Publication, OidClass::PublicationRel, OidClass::PublicationNamespace,
    OidClass::Trigger, OidClass::Constraint, OidClass::RowType,
];

pub(crate) fn class_of(tag: u8) -> Result<OidClass, StorageError> {
    (CLASSES.get(usize::from(tag).wrapping_sub(1)).copied())
        .ok_or_else(|| StorageError::Corrupt(alloc::format!("unknown OID class {tag}")))
}

/// `key` with the parent number it embeds moved to the parent's new one (an
/// enum label's `type-oid/label`, a serial sequence's `table-oid/column`).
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

    /// The object of `class` an OID names, unique within a class since 108.
    #[must_use]
    pub fn object_for_oid(&self, class: OidClass, oid: u32) -> Option<&str> {
        self.oids.key_of(class, oid)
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

    /// A relation's number: the process's counter's for a temporary one, else the catalog's.
    pub(crate) fn assign_relation_oid(&mut self, class: OidClass, key: &str) -> u32 {
        if spg_sql::namespace::bare_of(key).starts_with(Self::TEMP_NAME_MARKER) {
            self.assign_transient_oid(class, key)
        } else {
            self.assign_oid(class, key)
        }
    }

    pub(crate) fn assign_transient_oid(&mut self, class: OidClass, key: &str) -> u32 {
        let oid = NEXT_TRANSIENT.fetch_add(1, Ordering::Relaxed);
        let at = self.next_oid();
        let oids = self.oids.make_mut();
        oids.insert((class, String::from(key)), oid);
        oids.note_made_at(oid, at);
        oid
    }

    /// Where the object numbered `oid` was made among the rest, for an
    /// order by creation: a temporary one's number is the process's, so it
    /// is placed before the catalog's number given next after it.
    #[must_use]
    pub fn made_order(&self, oid: u32) -> (u32, u32) {
        match self.oids.made_at(oid) {
            Some(at) => (at, oid),
            None => (oid, u32::MAX),
        }
    }

    /// Make the `classes` entries exactly `wanted`, numbering the missing (temporary: per process).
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

    /// Register the numbers an older image's binary gave (see [`Self::renumber_legacy`]).
    pub fn set_legacy_numbers(&mut self, numbered: Vec<((OidClass, String), u32)>) {
        self.oids.make_mut().extend(numbered);
    }

    /// Recovery rebuilt this catalog from an older release's log: number it by that release's rule.
    pub fn mark_legacy_numbered(&mut self) {
        self.legacy_oids = true;
    }

    /// Whether this catalog was read from an image from before 108 and not yet renumbered.
    #[must_use]
    pub const fn has_legacy_numbers(&self) -> bool {
        self.legacy_oids
    }

    /// An index or a constraint's index of `table_key` was renamed: it keeps its OID and estimate.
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

    /// Take the table keyed `key` as `from` holds it now, with its OIDs: for a transaction's copy,
    /// taken before others committed changes to a table a statement is about to change.
    pub fn adopt_table_from(&mut self, from: &Catalog, key: &str) {
        let Some(table) = from.table_arc_by_key(key) else {
            return;
        };
        self.put_table_unchanged(key, table);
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

    /// Whether both catalogs hold the same tables under the same keys, each
    /// the one shared value: nobody wrote a table of one, made one or dropped
    /// one since they were one catalog. A table is only changed after a copy
    /// of a value that is shared.
    #[must_use]
    pub fn same_tables(&self, other: &Self) -> bool {
        self.by_name.len() == other.by_name.len()
            && (self.by_name.iter().zip(other.by_name.iter())).all(|((a, &i), (b, &j))| {
                a == b && alloc::sync::Arc::ptr_eq(&self.tables[i], &other.tables[j])
            })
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

    pub fn move_oid(&mut self, class: OidClass, old: &str, new: &str) {
        if let Some(oid) = self.oids.make_mut().remove(&(class, String::from(old))) {
            self.oids.make_mut().insert((class, String::from(new)), oid);
        }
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
        *self.oids.make_mut() = oids.into();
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
            field_collations: Vec::new(),
            field_ndims: Vec::new(),
            field_typmods: Vec::new(),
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

    fn table(name: &str) -> crate::TableSchema {
        crate::TableSchema::new(name, Vec::new())
    }

    #[test]
    fn a_table_written_made_or_dropped_on_either_side_is_not_the_same() {
        let mut start = Catalog::new();
        start.create_table(table("a")).unwrap();
        start.create_table(table("b")).unwrap();
        let differs = |change: &dyn Fn(&mut Catalog)| {
            let mut changed = start.clone();
            assert!(changed.same_tables(&start) && start.same_tables(&changed));
            change(&mut changed);
            assert_eq!(changed.same_tables(&start), start.same_tables(&changed));
            !changed.same_tables(&start)
        };
        assert!(differs(&|c| {
            c.get_by_key_mut("a").unwrap();
        }));
        assert!(differs(&|c| c.create_table(table("c")).unwrap()));
        assert!(differs(&|c| assert!(c.drop_table_by_key("b"))));
        // as many tables as before, one of them another's
        assert!(differs(&|c| {
            assert!(c.drop_table_by_key("b"));
            c.create_table(table("b")).unwrap();
        }));
        assert!(!differs(&|c| {
            c.create_enum_type(enum_def("e")).unwrap();
        }));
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
        // each type takes its array's number first
        assert_eq!(second.oid_of(OidClass::Type, "t2"), Some(NEW_OID_FLOOR + 1));
        assert_eq!(second.array_type_oid("t1"), Some(NEW_OID_FLOOR + 2));
        assert_eq!(second.oid_of(OidClass::Type, "t1"), Some(NEW_OID_FLOOR + 3));
        second.create_enum_type(enum_def("t3")).unwrap();
        assert_eq!(second.oid_of(OidClass::Type, "t3"), Some(NEW_OID_FLOOR + 5));
    }

    /// A temporary number keeps its place among the catalog's, a commit's
    /// renumbering of them too.
    #[test]
    fn a_temporary_number_is_ordered_where_it_was_given() {
        let start = Catalog::new();
        let mut first = start.clone();
        first.create_enum_type(enum_def("t2")).unwrap();
        let theirs = first.assign_transient_oid(OidClass::Table, "tmp0");
        let mut second = start.clone();
        second.create_enum_type(enum_def("t1")).unwrap();
        let mid = second.assign_transient_oid(OidClass::Table, "tmp1");
        second.create_enum_type(enum_def("t3")).unwrap();
        let last = second.assign_transient_oid(OidClass::Table, "tmp2");
        let order = |c: &Catalog, key: &str| c.made_order(c.oid_of(OidClass::Type, key).unwrap());
        let placed = |c: &Catalog| {
            assert!(order(c, "t1") < c.made_order(mid));
            assert!(c.made_order(mid) < c.made_order(c.array_type_oid("t3").unwrap()));
            assert!(order(c, "t3") < c.made_order(last));
        };
        placed(&second);
        second.merge_registries_from(&first, &start);
        assert_eq!(second.oid_of(OidClass::Type, "t3"), Some(NEW_OID_FLOOR + 5));
        placed(&second);
        // the committed side's temporary number stays after its own and
        // before this side's, renumbered after them
        assert!(order(&second, "t2") < second.made_order(theirs));
        assert!(second.made_order(theirs) < order(&second, "t1"));
        second.create_enum_type(enum_def("t4")).unwrap();
        assert!(second.made_order(last) < order(&second, "t4"));
    }
}
