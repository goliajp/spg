//! The ACLs granted on built-in types, functions and languages. Each
//! database has its own `pg_type`, `pg_proc` and `pg_language`, so each
//! keeps its own list, while a built-in's number is the same in every one:
//! the lists are filed by database as well as by kind and number
//! (FILE_VERSION 133). A tablespace's list is the cluster's, as its row is.

use alloc::string::String;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_u32};
use crate::schema_acls::{read_acl, write_acl};
use crate::{AclItem, Catalog, StorageError};

/// `(database, kind, oid)`; the datadir's own database is `""`.
pub(crate) type BuiltinAclKey = (String, u8, u32);

/// A built-in's list, with a function's name, so a call by name finds
/// whether its database has one without searching the built-ins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BuiltinAcl {
    name: String,
    acl: Vec<AclItem>,
}

/// Whether `(kind, oid)` is a built-in type (`T`), function (`f`) or
/// language (`L`), or a large object (`l`), whose list each database
/// keeps for itself.
pub(crate) fn per_database(kind: u8, oid: u32) -> bool {
    kind == b'l' || matches!(kind, b'T' | b'f' | b'L') && oid < crate::oids::NEW_OID_FLOOR
}

impl Catalog {
    fn builtin_key(&self, kind: u8, oid: u32) -> BuiltinAclKey {
        (self.names().database.clone().unwrap_or_default(), kind, oid)
    }

    fn is_session_database(&self, db: &str) -> bool {
        self.names().database.as_deref().unwrap_or_default() == db
    }

    pub(crate) fn builtin_acl_of(&self, kind: u8, oid: u32) -> Option<&[AclItem]> {
        let key = self.builtin_key(kind, oid);
        self.builtin_acls.get(&key).map(|b| b.acl.as_slice())
    }

    pub(crate) fn set_builtin_acl(&mut self, kind: u8, oid: u32, acl: Option<Vec<AclItem>>) {
        let name = self
            .builtin_acls
            .get(&self.builtin_key(kind, oid))
            .map(|b| b.name.clone());
        self.set_builtin_named_acl(kind, oid, &name.unwrap_or_default(), acl);
    }

    /// Replace the session database's list of built-in function `name`.
    pub fn set_builtin_function_acl(&mut self, oid: u32, name: &str, acl: Vec<AclItem>) {
        self.set_builtin_named_acl(b'f', oid, name, Some(acl));
    }

    fn set_builtin_named_acl(&mut self, kind: u8, oid: u32, name: &str, acl: Option<Vec<AclItem>>) {
        let key = self.builtin_key(kind, oid);
        match acl {
            Some(acl) => {
                let name = String::from(name);
                self.builtin_acls
                    .make_mut()
                    .insert(key, BuiltinAcl { name, acl })
            }
            None => self.builtin_acls.make_mut().remove(&key),
        };
    }

    /// Whether the session's database has a list for a built-in function
    /// called `name`.
    #[must_use]
    pub fn has_builtin_function_acl(&self, name: &str) -> bool {
        (self.builtin_acls.iter()).any(|((db, kind, _), b)| {
            *kind == b'f' && b.name == name && self.is_session_database(db)
        })
    }

    /// Whether any database has a list for a built-in: none, and every
    /// built-in holds its default everywhere.
    #[must_use]
    pub fn has_builtin_acls(&self) -> bool {
        !self.builtin_acls.is_empty()
    }

    /// The built-ins the session's database has lists for: kind, oid, list.
    pub fn builtin_acls_here(&self) -> impl Iterator<Item = (u8, u32, &[AclItem])> {
        (self.builtin_acls.iter())
            .filter(|((db, ..), _)| self.is_session_database(db))
            .map(|((_, kind, oid), b)| (*kind, *oid, b.acl.as_slice()))
    }

    /// Edit every list of the session's database (`here`) or of all of them.
    pub(crate) fn edit_builtin_acls(&mut self, here: bool, mut f: impl FnMut(&mut Vec<AclItem>)) {
        if self.builtin_acls.is_empty() {
            return;
        }
        let db = self.names().database.clone().unwrap_or_default();
        for ((d, ..), b) in self.builtin_acls.make_mut().iter_mut() {
            if !here || *d == db {
                f(&mut b.acl);
            }
        }
    }

    pub(crate) fn forget_database_builtin_acls(&mut self, db: &str) {
        if self.builtin_acls.keys().any(|(d, ..)| d == db) {
            self.builtin_acls.make_mut().retain(|(d, ..), _| d != db);
        }
    }

    pub(crate) fn move_database_builtin_acls(&mut self, old: &str, new: &str) {
        let moved: Vec<(BuiltinAclKey, BuiltinAcl)> = (self.builtin_acls.iter())
            .filter(|((d, ..), _)| d == old)
            .map(|(k, a)| (k.clone(), a.clone()))
            .collect();
        for ((_, kind, oid), acl) in moved {
            let map = self.builtin_acls.make_mut();
            map.remove(&(String::from(old), kind, oid));
            map.insert((String::from(new), kind, oid), acl);
        }
    }

    /// Before FILE_VERSION 133 a built-in's list was one for every
    /// database, filed with the user objects': it becomes the datadir's own.
    pub(crate) fn file_shared_builtin_acls(&mut self) {
        let shared: Vec<(u8, u32)> = (self.object_acls.keys())
            .filter(|(kind, oid)| per_database(*kind, *oid))
            .copied()
            .collect();
        for (kind, oid) in shared {
            if let Some(acl) = self.object_acls.make_mut().remove(&(kind, oid)) {
                let name = String::new();
                (self.builtin_acls.make_mut())
                    .insert((String::new(), kind, oid), BuiltinAcl { name, acl });
            }
        }
    }

    /// `[u32 n]([str database][u8 kind][u32 oid][str name][acl] × n)`.
    pub(crate) fn write_builtin_acls(&self, out: &mut Vec<u8>) {
        let n = u32::try_from(self.builtin_acls.len()).expect("≤ 4G lists");
        write_u32(out, n);
        for ((db, kind, oid), b) in self.builtin_acls.iter() {
            write_str(out, db);
            out.push(*kind);
            write_u32(out, *oid);
            write_str(out, &b.name);
            write_acl(out, &b.acl);
        }
    }

    pub(crate) fn read_builtin_acls(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        for _ in 0..cur.read_u32()? {
            let db = cur.read_str()?;
            let kind = cur.read_u8()?;
            let oid = cur.read_u32()?;
            let name = cur.read_str()?;
            let acl = read_acl(cur)?;
            (self.builtin_acls.make_mut()).insert((db, kind, oid), BuiltinAcl { name, acl });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use alloc::string::String;

    use crate::{AclItem, Catalog};

    fn usage_to(role: &str) -> alloc::vec::Vec<AclItem> {
        alloc::vec![AclItem {
            grantee: String::from(role),
            privs: crate::priv_bits::USAGE,
            grantable: 0,
            grantor: String::from("postgres"),
        }]
    }

    #[test]
    fn each_database_keeps_its_own_list() {
        let mut c = Catalog::new();
        c.set_database(Some(String::from("r")));
        c.set_object_acl(b'T', 23, Some(usage_to("rx")));
        c.set_database(None);
        assert_eq!(c.object_acl_of(b'T', 23), None);
        let mut back = Catalog::deserialize(&c.serialize()).unwrap();
        back.set_database(Some(String::from("r")));
        assert_eq!(
            back.object_acl_of(b'T', 23),
            Some(usage_to("rx").as_slice())
        );
        back.move_database_builtin_acls("r", "r2");
        assert_eq!(back.object_acl_of(b'T', 23), None);
        back.set_database(Some(String::from("r2")));
        assert!(back.object_acl_of(b'T', 23).is_some());
        back.forget_database_builtin_acls("r2");
        assert_eq!(back.object_acl_of(b'T', 23), None);
    }

    #[test]
    fn an_older_image_gives_a_builtin_s_list_to_the_datadir_s_database() {
        let mut c = Catalog::new();
        // a v132 writer filed it with the user objects', for every database
        c.object_acls.make_mut().insert((b'T', 23), usage_to("rx"));
        c.object_acls
            .make_mut()
            .insert((b'T', 1_000_001), usage_to("ry"));
        let mut back = Catalog::deserialize(&c.serialize_at(132)).unwrap();
        assert_eq!(
            back.object_acl_of(b'T', 23),
            Some(usage_to("rx").as_slice())
        );
        assert_eq!(
            back.object_acl_of(b'T', 1_000_001),
            Some(usage_to("ry").as_slice())
        );
        back.set_database(Some(String::from("r")));
        assert_eq!(back.object_acl_of(b'T', 23), None);
        assert!(back.object_acl_of(b'T', 1_000_001).is_some());
    }
}
