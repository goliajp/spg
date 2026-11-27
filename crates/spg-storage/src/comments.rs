//! `COMMENT ON`, held by the object's identity (FILE_VERSION 110+).
//!
//! The store was keyed by `"<kind>:<name>"`, so a comment stayed with the
//! name: a renamed table lost it, the next table made under the old name
//! took it over, and overloads of a function shared one. PostgreSQL keys
//! `pg_description` by (catalog, object, sub-object) OIDs; so does this,
//! except that a column is held by its table and its NAME — SPG numbers a
//! table's columns by position, and a dropped column moves the numbers of
//! the ones after it.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_str_long, write_u32};
use crate::{Catalog, OidClass, StorageError};

/// PostgreSQL's catalog OIDs, the `classoid` of a comment.
pub const PG_CLASS: u32 = 1259;
pub const PG_TYPE: u32 = 1247;
pub const PG_PROC: u32 = 1255;
pub const PG_NAMESPACE: u32 = 2615;
pub const PG_CONVERSION: u32 = 2607;
pub const PG_COLLATION: u32 = 3456;
pub const PG_TS_CONFIG: u32 = 3602;
pub const PG_CONSTRAINT: u32 = 2606;
pub const PG_TRIGGER: u32 = 2620;
/// Roles, whose numbers the role store keeps, not this catalog.
pub const PG_AUTHID: u32 = 1260;
/// `pg_largeobject`, the `classoid` of a comment on a large object.
pub const PG_LARGEOBJECT: u32 = 2613;

/// OIDs below this are built in: not numbered here, never dropped.
const FIRST_NUMBERED: u32 = 16_384;

/// What a comment is on.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum CommentTarget {
    /// An object, by the catalog it lives in and its OID.
    Object { class: u32, oid: u32 },
    /// A column, by its table's OID and its name.
    Column { table: u32, column: String },
    /// A database, by name: SPG is one database under every name it
    /// answers to, and numbers them by the order a session lists them.
    Database { name: String },
    /// A large object, by its database (`""` the datadir's own) and OID:
    /// two databases can each have one under a number.
    LargeObject { database: String, oid: u32 },
}

/// The registry classes whose OIDs live in `class`.
const fn registry_classes(class: u32) -> &'static [OidClass] {
    match class {
        PG_CLASS => &[
            OidClass::Table,
            OidClass::View,
            OidClass::Sequence,
            OidClass::SerialSequence,
            OidClass::Index,
            OidClass::ConstraintIndex,
            OidClass::IndexDecl,
            OidClass::CompositeRelation,
        ],
        PG_TYPE => &[OidClass::Type],
        PG_PROC => &[OidClass::Function],
        PG_NAMESPACE => &[OidClass::Schema],
        PG_CONVERSION => &[OidClass::Conversion],
        PG_COLLATION => &[OidClass::Collation],
        PG_TS_CONFIG => &[OidClass::TsConfig],
        PG_CONSTRAINT => &[OidClass::Constraint],
        PG_TRIGGER => &[OidClass::Trigger],
        _ => &[],
    }
}

impl Catalog {
    /// Set (`Some`) or remove (`None`) the comment on `target`.
    pub fn set_comment(&mut self, target: CommentTarget, text: Option<&str>) {
        let comments = self.comments.make_mut();
        match text {
            Some(t) => {
                comments.insert(target, String::from(t));
            }
            None => {
                comments.remove(&target);
            }
        }
    }

    #[must_use]
    pub fn comments(&self) -> &BTreeMap<CommentTarget, String> {
        &self.comments
    }

    /// Whether an object this catalog numbered with `oid` in `class` is
    /// still there. Built-in objects are not numbered here.
    #[must_use]
    fn holds_oid(&self, class: u32, oid: u32) -> bool {
        registry_classes(class)
            .iter()
            .any(|c| self.object_for_oid(*c, oid).is_some())
    }

    /// A column's comment follows it to its new name.
    pub fn rename_column_comment(&mut self, table: u32, old: &str, new: &str) {
        let from = CommentTarget::Column {
            table,
            column: String::from(old),
        };
        if let Some(text) = self.comments.make_mut().remove(&from) {
            let to = CommentTarget::Column {
                table,
                column: String::from(new),
            };
            self.comments.make_mut().insert(to, text);
        }
    }

    /// Remove the comment on a dropped column.
    pub fn drop_column_comment(&mut self, table: u32, column: &str) {
        let target = CommentTarget::Column {
            table,
            column: String::from(column),
        };
        if self.comments.contains_key(&target) {
            self.comments.make_mut().remove(&target);
        }
    }

    /// Drop the comments whose object is gone. Called wherever an OID
    /// leaves the registry, so a dropped object takes its comments along.
    pub(crate) fn prune_comments(&mut self) {
        if self.comments.is_empty() {
            return;
        }
        let gone = |t: &CommentTarget| match t {
            CommentTarget::Object { class, oid } => {
                *class != PG_AUTHID && *oid >= FIRST_NUMBERED && !self.holds_oid(*class, *oid)
            }
            CommentTarget::Column { table, .. } => {
                *table >= FIRST_NUMBERED && self.object_for_oid(OidClass::Table, *table).is_none()
            }
            CommentTarget::Database { .. } | CommentTarget::LargeObject { .. } => false,
        };
        let doomed: Vec<CommentTarget> =
            self.comments.keys().filter(|t| gone(t)).cloned().collect();
        if !doomed.is_empty() {
            let comments = self.comments.make_mut();
            for t in doomed {
                comments.remove(&t);
            }
        }
    }

    /// Every object's number, for [`Self::renumber_comments`].
    #[must_use]
    pub fn oid_numbers(&self) -> BTreeMap<(OidClass, String), u32> {
        self.oids.by_key().clone()
    }

    /// After an older image's objects were numbered again (see
    /// `renumber_legacy`): move each comment from an object's number in
    /// `before` to its number now.
    pub fn renumber_comments(&mut self, before: &BTreeMap<(OidClass, String), u32>) {
        // an index's key carries its table's number, which moved too
        let parents: BTreeMap<u32, u32> = before
            .iter()
            .filter(|((class, _), _)| matches!(class, OidClass::Table | OidClass::Type))
            .filter_map(|((class, key), old)| Some((*old, self.oid_of(*class, key)?)))
            .collect();
        let now: BTreeMap<u32, u32> = before
            .iter()
            .filter_map(|((class, key), old)| {
                let key = crate::oids::with_parent_renumbered(*class, key.clone(), &parents);
                Some((*old, self.oid_of(*class, &key)?))
            })
            .collect();
        let moved = |oid: &u32| now.get(oid).copied().unwrap_or(*oid);
        let comments = core::mem::take(self.comments.make_mut());
        *self.comments.make_mut() = comments
            .into_iter()
            .map(|(t, text)| {
                let t = match t {
                    CommentTarget::Object { class, oid } => CommentTarget::Object {
                        class,
                        oid: moved(&oid),
                    },
                    CommentTarget::Column { table, column } => CommentTarget::Column {
                        table: moved(&table),
                        column,
                    },
                    other => other,
                };
                (t, text)
            })
            .collect();
    }

    /// Comments an image from before 110 held by name, for the engine to
    /// re-key once the catalog is loaded; empty afterwards.
    pub fn take_legacy_comments(&mut self) -> Vec<(String, String)> {
        core::mem::take(&mut self.legacy_comments)
    }

    pub(crate) fn write_comments(&self, out: &mut Vec<u8>) {
        write_u32(
            out,
            u32::try_from(self.comments.len()).expect("≤ 4G comments"),
        );
        for (target, text) in self.comments.iter() {
            match target {
                CommentTarget::Object { class, oid } => {
                    out.push(0);
                    write_u32(out, *class);
                    write_u32(out, *oid);
                }
                CommentTarget::Column { table, column } => {
                    out.push(1);
                    write_u32(out, *table);
                    write_str(out, column);
                }
                CommentTarget::Database { name } => {
                    out.push(2);
                    write_str(out, name);
                }
                CommentTarget::LargeObject { database, oid } => {
                    out.push(3);
                    write_str(out, database);
                    write_u32(out, *oid);
                }
            }
            write_str_long(out, text);
        }
    }

    pub(crate) fn read_comments(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        let n = cur.read_u32()? as usize;
        let mut comments = BTreeMap::new();
        for _ in 0..n {
            let target = match cur.read_u8()? {
                0 => CommentTarget::Object {
                    class: cur.read_u32()?,
                    oid: cur.read_u32()?,
                },
                1 => CommentTarget::Column {
                    table: cur.read_u32()?,
                    column: cur.read_str()?,
                },
                2 => CommentTarget::Database {
                    name: cur.read_str()?,
                },
                3 => CommentTarget::LargeObject {
                    database: cur.read_str()?,
                    oid: cur.read_u32()?,
                },
                t => {
                    return Err(StorageError::Corrupt(alloc::format!(
                        "unknown comment target tag {t}"
                    )));
                }
            };
            comments.insert(target, cur.read_str_long()?);
        }
        *self.comments.make_mut() = comments;
        Ok(())
    }
}
