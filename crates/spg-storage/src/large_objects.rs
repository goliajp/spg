//! Large objects, each database's its own, as each PostgreSQL database
//! has its own `pg_largeobject`: one number can name an object in two
//! databases, and neither sees the other's. The datadir's own database
//! is `""`. Its objects are written where they always were (FILE_VERSION
//! 78); another database's after (134). An image written before 134 had
//! one set for every database, which becomes the datadir's own.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_u32};
use crate::{Catalog, CommentTarget, NonTableKind, StorageError};

impl Catalog {
    fn session_database(&self) -> String {
        self.names().database.clone().unwrap_or_default()
    }

    fn lo_key(&self, oid: u32) -> (String, u32) {
        (self.session_database(), oid)
    }

    /// v7.39 (round 287) — the session database's large objects, ascending
    /// by OID.
    pub fn large_objects(&self) -> impl Iterator<Item = (u32, &[u8])> {
        let here = self.session_database();
        (self.large_objects.iter())
            .filter(move |((db, _), _)| *db == here)
            .map(|((_, oid), bytes)| (*oid, bytes.as_slice()))
    }

    /// The bytes of one large object, or `None` when no such OID exists.
    #[must_use]
    pub fn large_object(&self, oid: u32) -> Option<&[u8]> {
        self.large_objects.get(&self.lo_key(oid)).map(Vec::as_slice)
    }

    /// The key a large object's owner is recorded under.
    #[must_use]
    pub fn large_object_owner_key(&self, oid: u32) -> String {
        self.db_local_key(&format!("{oid}")).into_owned()
    }

    /// Create a large object. `oid` of 0 means "pick one" — PG's
    /// `lo_create(0)` / `lo_creat(-1)` spelling. Errors when the
    /// requested OID is taken.
    pub fn create_large_object(&mut self, oid: u32, bytes: Vec<u8>) -> Result<u32, String> {
        let id = if oid == 0 {
            self.next_large_object_oid()
        } else {
            oid
        };
        let key = self.lo_key(id);
        if self.large_objects.contains_key(&key) {
            return Err(format!("large object {id} already exists"));
        }
        self.large_objects.make_mut().insert(key, bytes);
        Ok(id)
    }

    /// Overwrite `len` bytes at `offset` (0-based), growing the object
    /// with zero bytes if the write starts past the end — PG's
    /// `lo_put` semantics.
    pub fn put_large_object(&mut self, oid: u32, offset: usize, data: &[u8]) -> Result<(), String> {
        let key = self.lo_key(oid);
        let Some(buf) = self.large_objects.make_mut().get_mut(&key) else {
            return Err(format!("large object {oid} does not exist"));
        };
        let end = offset.saturating_add(data.len());
        if buf.len() < end {
            buf.resize(end, 0);
        }
        buf[offset..end].copy_from_slice(data);
        Ok(())
    }

    /// v7.39 (round 306) — `lo_truncate`. PG's truncate sets the object
    /// to exactly `len` bytes in BOTH directions: it shortens, and it
    /// GROWS with zero fill when `len` exceeds the current size.
    pub fn truncate_large_object(&mut self, oid: u32, len: usize) -> Result<(), String> {
        let key = self.lo_key(oid);
        let Some(buf) = self.large_objects.make_mut().get_mut(&key) else {
            return Err(format!("large object {oid} does not exist"));
        };
        buf.resize(len, 0);
        Ok(())
    }

    /// Remove a large object. `false` when the OID was not there.
    pub fn unlink_large_object(&mut self, oid: u32) -> bool {
        let key = self.lo_key(oid);
        self.large_objects.make_mut().remove(&key).is_some()
    }

    /// The next free OID in the large objects' own band, above the
    /// session database's highest and never below 500 000, clear of the
    /// tables' band, so a join of `pg_largeobject_metadata` against
    /// `pg_class` matches nothing by accident.
    fn next_large_object_oid(&self) -> u32 {
        self.large_objects()
            .map(|(oid, _)| oid)
            .max()
            .map_or(500_000, |m| m.saturating_add(1).max(500_000))
    }

    /// Database `db`'s large objects, their owners and comments, gone
    /// with it.
    pub(crate) fn forget_database_large_objects(&mut self, db: &str) {
        if self.large_objects.keys().any(|(d, _)| d == db) {
            self.large_objects.make_mut().retain(|(d, _), _| d != db);
        }
        let prefix = format!("{db}{}", spg_sql::namespace::SEP);
        let owners: Vec<String> = (self.object_owners.keys())
            .filter(|(k, name)| *k == NonTableKind::LargeObject && name.starts_with(&prefix))
            .map(|(_, name)| name.clone())
            .collect();
        for name in owners {
            self.clear_object_owner(NonTableKind::LargeObject, &name);
        }
        self.forget_large_object_comments(db);
    }

    /// Database `old`'s large objects, their owners and comments, now
    /// `new`'s.
    pub(crate) fn move_database_large_objects(&mut self, old: &str, new: &str) {
        let moved: Vec<((String, u32), Vec<u8>)> = (self.large_objects.iter())
            .filter(|((d, _), _)| d == old)
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for ((_, oid), bytes) in moved {
            let map = self.large_objects.make_mut();
            map.remove(&(String::from(old), oid));
            map.insert((String::from(new), oid), bytes);
        }
        let sep = spg_sql::namespace::SEP;
        let prefix = format!("{old}{sep}");
        let owners: Vec<(String, String)> = (self.object_owners.iter())
            .filter(|((k, name), _)| *k == NonTableKind::LargeObject && name.starts_with(&prefix))
            .map(|((_, name), owner)| (name.clone(), owner.clone()))
            .collect();
        for (name, owner) in owners {
            self.clear_object_owner(NonTableKind::LargeObject, &name);
            let to = format!("{new}{sep}{}", &name[prefix.len()..]);
            self.set_object_owner(NonTableKind::LargeObject, &to, &owner);
        }
        self.move_large_object_comments(old, new);
    }

    /// `[u32 n]([str database][u32 oid][u32 len][bytes] × n)`: every
    /// database's but the datadir's own.
    pub(crate) fn write_database_large_objects(&self, out: &mut Vec<u8>) {
        let others = self
            .large_objects
            .iter()
            .filter(|((db, _), _)| !db.is_empty());
        write_u32(
            out,
            u32::try_from(others.clone().count()).expect("≤ 4G large objects"),
        );
        for ((db, oid), bytes) in others {
            write_str(out, db);
            write_u32(out, *oid);
            write_u32(out, u32::try_from(bytes.len()).expect("≤ 4G per object"));
            out.extend_from_slice(bytes);
        }
    }

    pub(crate) fn read_database_large_objects(
        &mut self,
        cur: &mut Cursor,
    ) -> Result<(), StorageError> {
        for _ in 0..cur.read_u32()? {
            let db = cur.read_str()?;
            let oid = cur.read_u32()?;
            let len = cur.read_u32()? as usize;
            let bytes = cur.read_bytes(len)?;
            self.large_objects.make_mut().insert((db, oid), bytes);
        }
        Ok(())
    }

    /// The comment target of the session database's large object `oid`.
    #[must_use]
    pub fn large_object_comment(&self, oid: u32) -> CommentTarget {
        CommentTarget::LargeObject {
            database: self.session_database(),
            oid,
        }
    }

    fn forget_large_object_comments(&mut self, db: &str) {
        let gone = |t: &CommentTarget| matches!(t, CommentTarget::LargeObject { database, .. } if database == db);
        if self.comments.keys().any(gone) {
            self.comments.make_mut().retain(|t, _| !gone(t));
        }
    }

    fn move_large_object_comments(&mut self, old: &str, new: &str) {
        let moved: Vec<(u32, String)> = (self.comments.iter())
            .filter_map(|(t, text)| match t {
                CommentTarget::LargeObject { database, oid } if database == old => {
                    Some((*oid, text.clone()))
                }
                _ => None,
            })
            .collect();
        for (oid, text) in moved {
            let map = self.comments.make_mut();
            map.remove(&CommentTarget::LargeObject {
                database: String::from(old),
                oid,
            });
            map.insert(
                CommentTarget::LargeObject {
                    database: String::from(new),
                    oid,
                },
                text,
            );
        }
    }

    /// Before FILE_VERSION 134 a large object's comment was filed by
    /// `pg_largeobject` and its number, for every database: it becomes the
    /// datadir's own.
    pub(crate) fn file_shared_large_object_comments(&mut self) {
        let shared: Vec<u32> = (self.comments.keys())
            .filter_map(|t| match t {
                CommentTarget::Object {
                    class: crate::PG_LARGEOBJECT,
                    oid,
                } => Some(*oid),
                _ => None,
            })
            .collect();
        for oid in shared {
            let map = self.comments.make_mut();
            let object = CommentTarget::Object {
                class: crate::PG_LARGEOBJECT,
                oid,
            };
            if let Some(text) = map.remove(&object) {
                map.insert(
                    CommentTarget::LargeObject {
                        database: String::new(),
                        oid,
                    },
                    text,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::string::String;

    use crate::{Catalog, CommentTarget, NonTableKind, PG_LARGEOBJECT};

    #[test]
    fn a_number_names_one_object_per_database() {
        let mut c = Catalog::new();
        c.create_large_object(4242, b"hello".to_vec()).unwrap();
        c.set_database(Some(String::from("r")));
        assert_eq!(c.large_object(4242), None);
        c.create_large_object(4242, b"world".to_vec()).unwrap();
        let key = c.large_object_owner_key(4242);
        c.set_object_owner(NonTableKind::LargeObject, &key, "ro");
        c.set_comment(c.large_object_comment(4242), Some("in r"));
        let mut back = Catalog::deserialize(&c.serialize()).unwrap();
        back.set_database(Some(String::from("r")));
        assert_eq!(back.large_object(4242), Some(&b"world"[..]));
        back.move_database_large_objects("r", "r2");
        assert_eq!(back.large_object(4242), None);
        back.set_database(Some(String::from("r2")));
        let key = back.large_object_owner_key(4242);
        assert_eq!(
            back.object_owner(NonTableKind::LargeObject, &key),
            Some("ro")
        );
        assert!(
            back.comments()
                .contains_key(&back.large_object_comment(4242))
        );
        back.forget_database_large_objects("r2");
        assert_eq!(back.large_object(4242), None);
        assert!(back.comments().is_empty());
        back.set_database(None);
        assert_eq!(back.large_object(4242), Some(&b"hello"[..]));
    }

    #[test]
    fn an_older_image_gives_its_large_objects_to_the_datadir_s_database() {
        let mut c = Catalog::new();
        c.create_large_object(4242, b"hello".to_vec()).unwrap();
        // a v133 writer filed a large object's comment by `pg_largeobject`
        let object = CommentTarget::Object {
            class: PG_LARGEOBJECT,
            oid: 4242,
        };
        c.comments.make_mut().insert(object, String::from("shared"));
        let mut back = Catalog::deserialize(&c.serialize_at(133)).unwrap();
        assert_eq!(back.large_object(4242), Some(&b"hello"[..]));
        assert_eq!(
            back.comments()
                .get(&back.large_object_comment(4242))
                .map(String::as_str),
            Some("shared")
        );
        back.set_database(Some(String::from("r")));
        assert_eq!(back.large_object(4242), None);
    }
}
