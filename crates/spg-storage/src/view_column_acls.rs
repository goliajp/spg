//! The privileges granted on a view's columns (`GRANT SELECT (a) ON v`),
//! kept by the view's oid and the column's number (FILE_VERSION 119), so a
//! rename of either carries them along.

use alloc::vec::Vec;

use crate::codec::{Cursor, write_u16, write_u32};
use crate::schema_acls::{read_acl, write_acl};
use crate::{AclItem, Catalog, StorageError};

impl Catalog {
    /// What is granted on column `attnum` of the view with `oid`.
    #[must_use]
    pub fn view_column_acl_of(&self, oid: u32, attnum: u16) -> &[AclItem] {
        self.view_column_acls
            .get(&(oid, attnum))
            .map_or(&[], Vec::as_slice)
    }

    /// Every grant on a column of the view with `oid`.
    pub fn view_column_grants(&self, oid: u32) -> impl Iterator<Item = &AclItem> {
        let of_view = (oid, 0)..=(oid, u16::MAX);
        self.view_column_acls
            .range(of_view)
            .flat_map(|(_, acl)| acl)
    }

    /// Replace what is granted on a view's column; empty removes it.
    pub fn set_view_column_acl(&mut self, oid: u32, attnum: u16, acl: Vec<AclItem>) {
        if acl.is_empty() {
            self.view_column_acls.make_mut().remove(&(oid, attnum));
        } else {
            self.view_column_acls.make_mut().insert((oid, attnum), acl);
        }
    }

    /// Every column grant of the view with `oid` goes, with the view.
    pub(crate) fn forget_view_column_acls(&mut self, oid: u32) {
        if self.view_column_acls.keys().any(|(o, _)| *o == oid) {
            self.view_column_acls
                .make_mut()
                .retain(|(o, _), _| *o != oid);
        }
    }

    /// Each list, edited in place by `f`.
    pub(crate) fn edit_view_column_acls(&mut self, mut f: impl FnMut(u32, &mut Vec<AclItem>)) {
        if self.view_column_acls.is_empty() {
            return;
        }
        for ((oid, _), a) in self.view_column_acls.make_mut().iter_mut() {
            f(*oid, a);
        }
    }

    /// `[u32 n]([u32 oid][u16 attnum][acl] × n)`.
    pub(crate) fn write_view_column_acls(&self, out: &mut Vec<u8>) {
        write_u32(
            out,
            u32::try_from(self.view_column_acls.len()).expect("≤ 4G columns"),
        );
        for ((oid, attnum), acl) in self.view_column_acls.iter() {
            write_u32(out, *oid);
            write_u16(out, *attnum);
            write_acl(out, acl);
        }
    }

    pub(crate) fn read_view_column_acls(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        for _ in 0..cur.read_u32()? {
            let oid = cur.read_u32()?;
            let attnum = cur.read_u16()?;
            let acl = read_acl(cur)?;
            self.view_column_acls.make_mut().insert((oid, attnum), acl);
        }
        Ok(())
    }
}
