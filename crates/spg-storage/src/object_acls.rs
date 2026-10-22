//! ACLs kept by object oid — types (`T`), views (`v`) and built-in
//! functions (`f`), a built-in's per database — and a view's
//! `WITH (…)` options (FILE_VERSION 113). Keyed by oid, so a rename or a
//! move to another schema carries them along.

use alloc::string::String;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_u16, write_u32};
use crate::schema_acls::{read_acl, write_acl};
use crate::{AclItem, Catalog, StorageError};

impl Catalog {
    /// The ACL of the object of `kind` (`T` a type, `v` a view) with `oid`;
    /// `None` when it was never granted on.
    #[must_use]
    pub fn object_acl_of(&self, kind: u8, oid: u32) -> Option<&[AclItem]> {
        if crate::builtin_acls::per_database(kind, oid) {
            return self.builtin_acl_of(kind, oid);
        }
        self.object_acls.get(&(kind, oid)).map(Vec::as_slice)
    }

    /// Replace an object's ACL; `None` returns it to the default.
    pub fn set_object_acl(&mut self, kind: u8, oid: u32, acl: Option<Vec<AclItem>>) {
        if crate::builtin_acls::per_database(kind, oid) {
            return self.set_builtin_acl(kind, oid, acl);
        }
        match acl {
            Some(a) => {
                self.object_acls.make_mut().insert((kind, oid), a);
            }
            None => {
                self.object_acls.make_mut().remove(&(kind, oid));
            }
        }
    }

    #[must_use]
    pub fn type_acl_of(&self, oid: u32) -> Option<&[AclItem]> {
        self.object_acl_of(b'T', oid)
    }

    pub fn set_type_acl(&mut self, oid: u32, acl: Option<Vec<AclItem>>) {
        self.set_object_acl(b'T', oid, acl);
    }

    /// `[u32 n]([u8 kind][u32 oid][acl] × n)`, then
    /// `[u32 m]([u32 oid][u16 k]([str name][str value] × k) × m)`, then the
    /// databases `CREATE DATABASE` made: `[u32 d]([str name] × d)`.
    pub(crate) fn write_object_acls(&self, out: &mut Vec<u8>) {
        write_u32(
            out,
            u32::try_from(self.object_acls.len()).expect("≤ 4G objects"),
        );
        for ((kind, oid), acl) in self.object_acls.iter() {
            out.push(*kind);
            write_u32(out, *oid);
            write_acl(out, acl);
        }
        write_u32(
            out,
            u32::try_from(self.view_options.len()).expect("≤ 4G views"),
        );
        for (oid, opts) in self.view_options.iter() {
            write_u32(out, *oid);
            write_u16(out, u16::try_from(opts.len()).expect("≤ 65k options"));
            for (name, value) in opts {
                write_str(out, name);
                write_str(out, value);
            }
        }
        let dbs = &self.created_databases;
        write_u32(out, u32::try_from(dbs.len()).expect("≤ 4G databases"));
        for name in dbs.iter() {
            write_str(out, name);
        }
    }

    pub(crate) fn read_object_acls(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        let n = cur.read_u32()? as usize;
        for _ in 0..n {
            let kind = cur.read_u8()?;
            let oid = cur.read_u32()?;
            let acl = read_acl(cur)?;
            self.object_acls.make_mut().insert((kind, oid), acl);
        }
        let n = cur.read_u32()? as usize;
        for _ in 0..n {
            let oid = cur.read_u32()?;
            let m = usize::from(cur.read_u16()?);
            let mut opts = Vec::with_capacity(m);
            for _ in 0..m {
                opts.push((cur.read_str()?, cur.read_str()?));
            }
            self.view_options.make_mut().insert(oid, opts);
        }
        for _ in 0..cur.read_u32()? {
            let name = cur.read_str()?;
            self.created_databases.make_mut().insert(name);
        }
        Ok(())
    }

    /// A view's `WITH (…)` options, in the order they were set.
    #[must_use]
    pub fn view_options_of(&self, oid: u32) -> &[(String, String)] {
        self.view_options.get(&oid).map_or(&[], Vec::as_slice)
    }

    /// Replace a view's options; empty removes them.
    pub fn set_view_options(&mut self, oid: u32, opts: Vec<(String, String)>) {
        if opts.is_empty() {
            self.view_options.make_mut().remove(&oid);
        } else {
            self.view_options.make_mut().insert(oid, opts);
        }
    }

    /// A view's output column names, as `RENAME COLUMN` leaves them.
    pub fn set_view_columns(&mut self, key: &str, columns: Vec<String>) {
        if let Some(v) = self.views.make_mut().get_mut(key) {
            v.columns = columns;
            self.mark_nontable_dirty(crate::NonTableKind::View, key);
        }
    }

    /// A view's check option (0 none, 1 local, 2 cascaded) set by
    /// `ALTER VIEW … SET (check_option = …)`.
    pub fn set_view_check_option(&mut self, key: &str, code: u8) {
        if let Some(v) = self.views.make_mut().get_mut(key) {
            v.check_option = code;
            self.mark_nontable_dirty(crate::NonTableKind::View, key);
        }
    }
}
