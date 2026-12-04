//! A schema's ACL, and the default privileges `ALTER DEFAULT PRIVILEGES`
//! records (FILE_VERSION 106+).
//!
//! A schema with no entry has never been granted on and has PostgreSQL's
//! default; one whose entry is empty has had everything revoked (`{}`, not
//! NULL). Images before 106 carried only `public`'s, in a slot of their own
//! that is read into here. A default ACL is keyed by the role
//! whose future objects it covers, the schema it is limited to (empty for
//! all) and PostgreSQL's object-type letter (`r`, `S`, `f`, `T`, `n`).

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_u16, write_u32};
use crate::{AclItem, Catalog, NonTableKind, OidClass, StorageError};

/// `(role, schema or "", object type)`.
pub type DefaultAclKey = (String, String, u8);

fn default_acl_oid_key(key: &DefaultAclKey) -> String {
    alloc::format!("{}\0{}\0{}", key.0, key.1, char::from(key.2))
}

pub(crate) fn write_acl(out: &mut Vec<u8>, acl: &[AclItem]) {
    write_u16(out, u16::try_from(acl.len()).expect("≤ 65k aclitems"));
    for a in acl {
        write_str(out, &a.grantee);
        write_u16(out, a.privs);
        write_u16(out, a.grantable);
        write_str(out, &a.grantor);
    }
}

/// A table's, sequence's, function's or the database's ACL. From
/// FILE_VERSION 107 a count of `NOT_SET` is "never granted on"; before, an
/// empty list was, and an emptied one could not be written.
pub(crate) fn write_opt_acl(out: &mut Vec<u8>, acl: Option<&[AclItem]>, version: u8) {
    match acl {
        Some(a) => {
            assert!(a.len() < usize::from(NOT_SET), "≤ 65k aclitems");
            write_acl(out, a);
        }
        None => write_u16(out, if version >= 107 { NOT_SET } else { 0 }),
    }
}

pub(crate) fn read_opt_acl(
    cur: &mut Cursor,
    version: u8,
) -> Result<Option<Vec<AclItem>>, StorageError> {
    let n = cur.read_u16()?;
    if version >= 107 && n == NOT_SET {
        return Ok(None);
    }
    let acl = read_acl_items(cur, n)?;
    Ok((version >= 107 || !acl.is_empty()).then_some(acl))
}

const NOT_SET: u16 = u16::MAX;

pub(crate) fn read_acl(cur: &mut Cursor) -> Result<Vec<AclItem>, StorageError> {
    let n = cur.read_u16()?;
    read_acl_items(cur, n)
}

fn read_acl_items(cur: &mut Cursor, n: u16) -> Result<Vec<AclItem>, StorageError> {
    let n = usize::from(n);
    let mut acl = Vec::with_capacity(n);
    for _ in 0..n {
        let grantee = cur.read_str()?;
        let privs = cur.read_u16()?;
        let grantable = cur.read_u16()?;
        let grantor = cur.read_str()?;
        acl.push(AclItem {
            grantee,
            privs,
            grantable,
            grantor,
        });
    }
    Ok(acl)
}

impl Catalog {
    /// `schema`'s ACL; `None` when nothing was ever granted on it.
    #[must_use]
    pub fn schema_acl_of(&self, schema: &str) -> Option<&[AclItem]> {
        self.schema_acls
            .get(self.schema_key(schema).as_ref())
            .map(Vec::as_slice)
    }

    /// `schema`'s ACL for writing, when it has one.
    pub fn schema_acl_mut(&mut self, schema: &str) -> Option<&mut Vec<AclItem>> {
        let key = self.schema_key(schema).into_owned();
        if !self.schema_acls.contains_key(&key) {
            return None;
        }
        self.schema_acls.make_mut().get_mut(&key)
    }

    /// `schema`'s ACL for writing, set to `default()` first if it had none.
    pub fn schema_acl_or_insert_with(
        &mut self,
        schema: &str,
        default: impl FnOnce() -> Vec<AclItem>,
    ) -> &mut Vec<AclItem> {
        let key = self.schema_key(schema).into_owned();
        self.schema_acls
            .make_mut()
            .entry(key)
            .or_insert_with(default)
    }

    /// Replace `schema`'s ACL; `None` returns it to the default.
    pub fn set_schema_acl(&mut self, schema: &str, acl: Option<Vec<AclItem>>) {
        let key = self.schema_key(schema).into_owned();
        match acl {
            Some(a) => {
                self.schema_acls.make_mut().insert(key, a);
            }
            None => {
                self.schema_acls.make_mut().remove(&key);
            }
        }
    }

    /// The role that owns `schema`, when one was recorded.
    #[must_use]
    pub fn schema_owner(&self, schema: &str) -> Option<&str> {
        self.object_owner(NonTableKind::Schema, self.schema_key(schema).as_ref())
    }

    /// The default privileges set `IN SCHEMA old`, now for `new`; each
    /// database's are its own, kept under the schema's key there.
    pub(crate) fn move_schema_default_acls(&mut self, old: &str, new: &str) {
        let (old, new) = (
            self.schema_key(old).into_owned(),
            self.schema_key(new).into_owned(),
        );
        self.rekey_default_acls(|schema| (schema == old).then(|| new.clone()));
    }

    /// Each default-privileges row whose schema part `to` maps, under the
    /// schema it gives, with its number.
    pub(crate) fn rekey_default_acls(&mut self, to: impl Fn(&str) -> Option<String>) {
        let keys: Vec<(DefaultAclKey, String)> = (self.default_acls.keys())
            .filter_map(|k| to(&k.1).map(|s| (k.clone(), s)))
            .collect();
        for (key, schema) in keys {
            let acl = self.default_acls.make_mut().remove(&key).expect("listed");
            let moved = (key.0.clone(), schema, key.2);
            self.move_oid(
                OidClass::DefaultAcl,
                &default_acl_oid_key(&key),
                &default_acl_oid_key(&moved),
            );
            self.default_acls.make_mut().insert(moved, acl);
        }
    }

    /// The default-privileges rows whose schema part `gone` names, with their numbers.
    pub(crate) fn forget_default_acls(&mut self, gone: impl Fn(&str) -> bool) {
        let keys: Vec<DefaultAclKey> = (self.default_acls.keys())
            .filter(|k| gone(&k.1))
            .cloned()
            .collect();
        for key in keys {
            self.default_acls.make_mut().remove(&key);
            self.forget_oid(OidClass::DefaultAcl, &default_acl_oid_key(&key));
        }
    }

    /// `key` as this database keeps it: the schema part under its key, and
    /// "every schema" as this database's.
    fn default_acl_key_here(&self, key: &DefaultAclKey) -> DefaultAclKey {
        (key.0.clone(), self.schema_key(&key.1).into_owned(), key.2)
    }

    /// The default privileges set in the session's database, by role, schema
    /// name (empty for every schema) and object type.
    #[must_use]
    pub fn default_acls(&self) -> BTreeMap<DefaultAclKey, Vec<AclItem>> {
        (self.default_acls.iter())
            .filter_map(|(k, acl)| {
                let schema = String::from(self.local_name(&k.1)?);
                Some(((k.0.clone(), schema, k.2), acl.clone()))
            })
            .collect()
    }

    /// A default-privileges row, made (and numbered) if there was none.
    pub fn default_acl_mut(&mut self, key: DefaultAclKey) -> &mut Vec<AclItem> {
        let key = self.default_acl_key_here(&key);
        let k = default_acl_oid_key(&key);
        if self.oid_of(OidClass::DefaultAcl, &k).is_none() {
            self.assign_oid(OidClass::DefaultAcl, &k);
        }
        self.default_acls.make_mut().entry(key).or_default()
    }

    pub fn remove_default_acl(&mut self, key: &DefaultAclKey) {
        let key = self.default_acl_key_here(key);
        self.default_acls.make_mut().remove(&key);
        self.forget_oid(OidClass::DefaultAcl, &default_acl_oid_key(&key));
    }

    /// The oid of a default-privileges row, in the order rows were made.
    #[must_use]
    pub fn default_acl_oid(&self, key: &DefaultAclKey) -> Option<u32> {
        let key = self.default_acl_key_here(key);
        self.oid_of(OidClass::DefaultAcl, &default_acl_oid_key(&key))
    }

    /// A dropped schema takes its ACL and owner with it, by its key.
    pub(crate) fn forget_schema(&mut self, schema: &str) {
        self.schema_acls.make_mut().remove(schema);
        self.clear_object_owner(NonTableKind::Schema, schema);
    }

    /// Layout: `[u32 n]([str schema][acl] × n)` then
    /// `[u32 m]([str role][str schema][u8 type][acl] × m)`.
    pub(crate) fn write_schema_acls(&self, out: &mut Vec<u8>) {
        write_u32(
            out,
            u32::try_from(self.schema_acls.len()).expect("≤ 4G schemas"),
        );
        for (schema, acl) in self.schema_acls.iter() {
            write_str(out, schema);
            write_acl(out, acl);
        }
        write_u32(
            out,
            u32::try_from(self.default_acls.len()).expect("≤ 4G defaults"),
        );
        for ((role, schema, kind), acl) in self.default_acls.iter() {
            write_str(out, role);
            write_str(out, schema);
            out.push(*kind);
            write_acl(out, acl);
        }
    }

    pub(crate) fn read_schema_acls(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        let n = cur.read_u32()? as usize;
        for _ in 0..n {
            let schema = cur.read_str()?;
            let acl = read_acl(cur)?;
            self.schema_acls.make_mut().insert(schema, acl);
        }
        let m = cur.read_u32()? as usize;
        for _ in 0..m {
            let role = cur.read_str()?;
            let schema = cur.read_str()?;
            let kind = cur.read_u8()?;
            let acl = read_acl(cur)?;
            self.default_acls
                .make_mut()
                .insert((role, schema, kind), acl);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use alloc::string::String;
    use alloc::vec::Vec;

    use crate::codec::write_u32;
    use crate::{AclItem, Catalog, FILE_MAGIC, priv_bits};

    /// An image from before 106 kept `public`'s ACL in the slot just ahead
    /// of the database's, and had no schema-ACL appendix.
    #[test]
    fn a_v105_image_reads_publics_acl_from_its_old_slot() {
        let mut c = Catalog::new();
        c.database_acl_mut()
            .get_or_insert_with(Vec::new)
            .push(AclItem {
                grantee: "zz_marker".into(),
                privs: priv_bits::CONNECT,
                grantable: 0,
                grantor: "zz_grantor".into(),
            });
        let img = c.serialize();
        let body = &img[..img.len() - 4];
        let mut db = Vec::new();
        super::write_opt_acl(&mut db, c.database_acl(), crate::FILE_VERSION);
        let at = body
            .windows(db.len())
            .position(|w| w == db.as_slice())
            .expect("database ACL in the image");
        assert_eq!(&body[at - 2..at], &[0, 0], "public's old slot, empty");
        let public = alloc::vec![AclItem {
            grantee: String::new(),
            privs: priv_bits::USAGE | priv_bits::CREATE,
            grantable: 0,
            grantor: "pg_database_owner".into(),
        }];
        let mut v105 = body[..at - 2].to_vec();
        super::write_acl(&mut v105, &public);
        // Without the two empty counts of the 106 appendix, and the 108, 109,
        // 110, 112, 113 (three counts), 116, 119-123, 125-127, 132-136, 141, 144 (three), 148-150, 152 and 153 ones.
        v105.extend_from_slice(&body[at..body.len() - 153]);
        v105[FILE_MAGIC.len()] = 105;
        let crc = spg_crypto::crc32c::crc32c(&v105);
        write_u32(&mut v105, crc);
        let restored = Catalog::deserialize(&v105).expect("v105 image loads");
        assert_eq!(restored.schema_acl_of("public"), Some(public.as_slice()));
        assert_eq!(restored.schema_acl_of("s"), None);
    }

    /// From 107 an empty list and no list are two things; before, an empty
    /// count was the only way to say "never granted on".
    #[test]
    fn an_acl_count_reads_by_the_images_version() {
        use crate::codec::Cursor;
        let read = |bytes: &[u8], version| {
            super::read_opt_acl(&mut Cursor::new(bytes), version).expect("reads")
        };
        assert_eq!(read(&[0, 0], 106), None);
        assert_eq!(read(&[0, 0], 107), Some(Vec::new()));
        assert_eq!(read(&[0xFF, 0xFF], 107), None);
        let mut out = Vec::new();
        super::write_opt_acl(&mut out, None, 107);
        super::write_opt_acl(&mut out, Some(&[]), 107);
        super::write_opt_acl(&mut out, None, 106);
        assert_eq!(out, [0xFF, 0xFF, 0, 0, 0, 0]);
    }
}
