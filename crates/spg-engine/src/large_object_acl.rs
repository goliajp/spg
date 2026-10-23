//! A large object's owner and privileges, as PostgreSQL keeps them: the
//! creating role owns it; reading takes SELECT and writing UPDATE, which
//! the owner holds until revoked and PUBLIC does not; unlinking it or
//! giving it away takes being its owner. A superuser is never refused.

use alloc::string::String;

use spg_storage::{NonTableKind, priv_bits};

use crate::acl::list::{self, Change, LARGE_OBJECT, Target};
use crate::role_directory::RoleDirectory;
use crate::{Engine, EngineError};

/// The object-ACL kind a large object's list is kept under.
const KIND: u8 = b'l';

fn denied(oid: u32) -> EngineError {
    EngineError::Unsupported(alloc::format!("permission denied for large object {oid}"))
}

fn missing(oid: u32) -> EngineError {
    refused(alloc::format!("large object {oid} does not exist"))
}

/// A refusal about a large object with PostgreSQL's SQLSTATE: one taken
/// is 42710, one missing or a descriptor not open 42704.
pub(crate) fn refused(message: String) -> EngineError {
    let sqlstate = if message.ends_with("already exists") {
        "42710"
    } else {
        "42704"
    };
    EngineError::Raised {
        sqlstate: alloc::borrow::Cow::Borrowed(sqlstate),
        message,
    }
}

impl Engine {
    /// The role that owns large object `oid`.
    pub(crate) fn large_object_owner(&self, oid: u32) -> String {
        let cat = self.active_catalog();
        let recorded =
            cat.object_owner(NonTableKind::LargeObject, &cat.large_object_owner_key(oid));
        String::from(RoleDirectory::of(self).owner_name(recorded))
    }

    /// Large object `oid`'s list; `None` for the default.
    pub(crate) fn large_object_acl(&self, oid: u32) -> Option<&[spg_storage::AclItem]> {
        self.active_catalog().object_acl_of(KIND, oid)
    }

    /// The role creating large object `oid` owns it.
    pub(crate) fn note_large_object_owner(&mut self, oid: u32) {
        let role = String::from(self.current_role());
        let key = self.active_catalog().large_object_owner_key(oid);
        (self.active_catalog_mut()).set_object_owner(NonTableKind::LargeObject, &key, &role);
    }

    /// An unlinked large object's owner and privileges go with it.
    pub(crate) fn forget_large_object(&mut self, oid: u32) {
        let cat = self.active_catalog_mut();
        let key = cat.large_object_owner_key(oid);
        cat.clear_object_owner(NonTableKind::LargeObject, &key);
        cat.set_object_acl(KIND, oid, None);
        let comment = cat.large_object_comment(oid);
        cat.set_comment(comment, None);
    }

    /// The statement ended: when it `failed` outside a transaction, each
    /// large object it changed as it found it (a transaction's ROLLBACK
    /// takes them back from its copy).
    pub(crate) fn take_back_large_objects(&mut self, failed: bool) {
        let found = crate::stmt_large_objects::take();
        if let (true, None, Some((before, changed))) = (failed, self.own_open_tx(), found) {
            for oid in changed {
                self.restore_large_object(&before, oid);
            }
        }
    }

    /// `oid` as it was in `before`: its bytes, owner, privileges and comment.
    fn restore_large_object(&mut self, before: &spg_storage::Catalog, oid: u32) {
        let key = before.large_object_owner_key(oid);
        let owner = before
            .object_owner(NonTableKind::LargeObject, &key)
            .map(String::from);
        let acl = before.object_acl_of(KIND, oid).map(<[_]>::to_vec);
        let comment = before.large_object_comment(oid);
        let text = before.comments().get(&comment).cloned();
        let cat = self.active_catalog_mut();
        cat.unlink_large_object(oid);
        if let Some(bytes) = before.large_object(oid) {
            (cat.create_large_object(oid, bytes.to_vec())).expect("the object was just removed");
        }
        match owner {
            Some(o) => cat.set_object_owner(NonTableKind::LargeObject, &key, &o),
            None => cat.clear_object_owner(NonTableKind::LargeObject, &key),
        }
        cat.set_object_acl(KIND, oid, acl);
        cat.set_comment(comment, text.as_deref());
    }

    /// Refuse a role that does not own large object `oid`; a missing one is
    /// left to the statement's own error.
    pub(crate) fn require_large_object_owner(&self, oid: u32) -> Result<(), EngineError> {
        if self.active_catalog().large_object(oid).is_none() {
            return Ok(());
        }
        let owner = self.large_object_owner(oid);
        self.require_owner(Some(&owner), || alloc::format!("large object {oid}"))
    }

    /// Refuse a role that holds none of `wanted` on large object `oid`.
    pub(crate) fn require_large_object_privilege(
        &self,
        oid: u32,
        wanted: u16,
    ) -> Result<(), EngineError> {
        if self.is_superuser() || self.active_catalog().large_object(oid).is_none() {
            return Ok(());
        }
        let roles = self.effective_users().effective_roles(self.current_role());
        let acl = self.active_catalog().object_acl_of(KIND, oid);
        let held = list::held(acl, LARGE_OBJECT, &self.large_object_owner(oid), &roles);
        if held & wanted == wanted {
            Ok(())
        } else {
            Err(denied(oid))
        }
    }

    /// `lo_open(oid, mode)`: reading takes SELECT, writing UPDATE.
    pub(crate) fn require_large_object_open(&self, oid: u32, mode: i64) -> Result<(), EngineError> {
        if mode & 0x0004_0000 != 0 {
            self.require_large_object_privilege(oid, priv_bits::SELECT)?;
        }
        if mode & 0x0002_0000 != 0 {
            self.require_large_object_privilege(oid, priv_bits::UPDATE)?;
        }
        Ok(())
    }

    /// `GRANT` / `REVOKE … ON LARGE OBJECT oid`.
    pub(crate) fn acl_apply_large_object(
        &mut self,
        written: &str,
        change: &Change<'_>,
    ) -> Result<(), EngineError> {
        let oid: u32 = written.parse().unwrap_or(u32::MAX);
        if self.active_catalog().large_object(oid).is_none() {
            return Err(EngineError::Unsupported(alloc::format!(
                "large object {written} does not exist"
            )));
        }
        let owner = self.large_object_owner(oid);
        let in_force = self
            .active_catalog()
            .object_acl_of(KIND, oid)
            .map_or_else(|| LARGE_OBJECT.list(&owner), <[_]>::to_vec);
        let target = Target {
            kind: "large object",
            name: written,
            owner: &owner,
        };
        let (mask, grantor) =
            self.grant_authority(&target, &in_force, change.mask, change.grant)?;
        let mut next = in_force;
        list::edit(
            &mut next,
            mask,
            change.grantees,
            change.grant,
            change.grant_option,
            &grantor,
            change.cascade,
        )?;
        self.active_catalog_mut()
            .set_object_acl(KIND, oid, Some(next));
        Ok(())
    }

    /// `ALTER LARGE OBJECT oid OWNER TO role`: by the owner, to a role it
    /// can become; the list's owner entries move to the new owner.
    pub(crate) fn set_large_object_owner(
        &mut self,
        written: &str,
        role: &str,
    ) -> Result<(), EngineError> {
        let oid: u32 = written.parse().unwrap_or(u32::MAX);
        if self.active_catalog().large_object(oid).is_none() {
            return Err(missing(oid));
        }
        self.require_large_object_owner(oid)?;
        self.require_can_set_role(role)?;
        let old = self.large_object_owner(oid);
        let cat = self.active_catalog_mut();
        if let Some(mut acl) = cat.object_acl_of(KIND, oid).map(<[_]>::to_vec) {
            list::change_owner(&mut acl, &old, role);
            cat.set_object_acl(KIND, oid, Some(acl));
        }
        let key = cat.large_object_owner_key(oid);
        cat.set_object_owner(NonTableKind::LargeObject, &key, role);
        Ok(())
    }

    /// What `COMMENT ON LARGE OBJECT n` is on, refused as PostgreSQL does.
    pub(crate) fn large_object_comment_target(
        &self,
        written: &str,
    ) -> Result<spg_storage::CommentTarget, EngineError> {
        let oid = written.parse::<u32>().unwrap_or(u32::MAX);
        if self.active_catalog().large_object(oid).is_none() {
            return Err(missing(oid));
        }
        self.require_large_object_owner(oid)?;
        Ok(self.active_catalog().large_object_comment(oid))
    }

    /// `pg_largeobject_metadata`'s `lomowner` and `lomacl` for `oid`.
    pub(crate) fn large_object_metadata(&self, oid: u32) -> (i64, Option<String>) {
        let cat = self.active_catalog();
        let key = cat.large_object_owner_key(oid);
        let owner =
            RoleDirectory::of(self).owner_oid(cat.object_owner(NonTableKind::LargeObject, &key));
        (owner, list::render(cat.object_acl_of(KIND, oid)))
    }
}
