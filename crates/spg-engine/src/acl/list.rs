//! The rules one ACL list follows, whatever it is on: a table, a sequence,
//! a function, a schema or the database.
//!
//! PostgreSQL 18.6, measured: an object nobody has granted on has no list
//! (NULL) and holds a default — the owner everything, and for some kinds
//! PUBLIC something too. The first GRANT or REVOKE, even one that changes
//! nothing, writes that default out; from then on the list is all there is.
//! An entry left with no privileges is dropped, the owner's included, so a
//! list with everything revoked is `{}` and the owner holds nothing. The
//! owner (or a superuser) grants in the owner's name; anyone else only what
//! it holds WITH GRANT OPTION, in its own.

use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{AclItem, priv_bits};

use crate::role_directory::RoleDirectory;
use crate::{Engine, EngineError};

/// What an object of one kind starts with.
#[derive(Clone, Copy)]
pub(crate) struct Defaults {
    pub owner: u16,
    pub public: u16,
    /// PUBLIC's entry comes first (functions).
    pub public_first: bool,
}

pub(crate) const TABLE: Defaults = Defaults {
    owner: priv_bits::ALL,
    public: 0,
    public_first: false,
};
pub(crate) const SEQUENCE: Defaults = Defaults {
    owner: priv_bits::ALL_SEQUENCE,
    public: 0,
    public_first: false,
};
pub(crate) const FUNCTION: Defaults = Defaults {
    owner: priv_bits::EXECUTE,
    public: priv_bits::EXECUTE,
    public_first: true,
};
pub(crate) const DATABASE: Defaults = Defaults {
    owner: priv_bits::ALL_DATABASE,
    public: priv_bits::CONNECT | priv_bits::TEMPORARY,
    public_first: false,
};

impl Defaults {
    pub(crate) fn list(self, owner: &str) -> Vec<AclItem> {
        let item = |grantee: &str, privs| AclItem {
            grantee: String::from(grantee),
            privs,
            grantable: 0,
            grantor: String::from(owner),
        };
        let mut acl = alloc::vec![item(owner, self.owner)];
        if self.public != 0 {
            let public = item("", self.public);
            if self.public_first {
                acl.insert(0, public);
            } else {
                acl.push(public);
            }
        }
        acl
    }
}

/// The privileges `roles` (a role's effective set) hold, from the list or,
/// when there is none, the default.
pub(crate) fn held(
    acl: Option<&[AclItem]>,
    defaults: Defaults,
    owner: &str,
    roles: &BTreeSet<String>,
) -> u16 {
    let is = |grantee: &str| roles.iter().any(|r| grantee.eq_ignore_ascii_case(r));
    match acl {
        None => defaults.public | if is(owner) { defaults.owner } else { 0 },
        Some(list) => list
            .iter()
            .filter(|a| a.grantee.is_empty() || is(&a.grantee))
            .fold(0, |h, a| h | a.privs),
    }
}

/// What `roles` may pass on.
fn grantable(acl: &[AclItem], roles: &BTreeSet<String>) -> u16 {
    acl.iter()
        .filter(|a| roles.iter().any(|r| a.grantee.eq_ignore_ascii_case(r)))
        .fold(0, |h, a| h | a.grantable)
}

/// `relacl` / `proacl` / `nspacl` / `datacl`: NULL with no list, `{}` for an
/// empty one.
pub(crate) fn render(acl: Option<&[AclItem]>) -> Option<String> {
    acl.map(|a| crate::acl::render_acl_list(a).unwrap_or_else(|| String::from("{}")))
}

/// Apply a GRANT or REVOKE of `mask` to a written-out list.
pub(crate) fn edit(
    acl: &mut Vec<AclItem>,
    mask: u16,
    grantees: &[String],
    grant: bool,
    grant_option: bool,
    grantor: &str,
) {
    for g in grantees {
        let at = acl.iter().position(|a| a.grantee.eq_ignore_ascii_case(g));
        match (grant, at) {
            (true, Some(i)) => {
                acl[i].privs |= mask;
                if grant_option {
                    acl[i].grantable |= mask;
                }
            }
            (true, None) => acl.push(AclItem {
                grantee: g.clone(),
                privs: mask,
                grantable: if grant_option { mask } else { 0 },
                grantor: String::from(grantor),
            }),
            (false, Some(i)) => {
                // `REVOKE GRANT OPTION FOR` takes only the right to pass on.
                acl[i].grantable &= !mask;
                if !grant_option {
                    acl[i].privs &= !mask;
                }
                if acl[i].privs == 0 {
                    acl.remove(i);
                }
            }
            (false, None) => {}
        }
    }
}

/// An ACL's old owner replaced by the new one, as grantee and as grantor,
/// with entries that now coincide merged.
pub(crate) fn change_owner(acl: &mut Vec<AclItem>, old: &str, new: &str) {
    for a in acl.iter_mut() {
        if a.grantee.eq_ignore_ascii_case(old) {
            a.grantee = String::from(new);
        }
        if a.grantor.eq_ignore_ascii_case(old) {
            a.grantor = String::from(new);
        }
    }
    let mut merged: Vec<AclItem> = Vec::with_capacity(acl.len());
    for a in acl.drain(..) {
        match merged
            .iter_mut()
            .find(|m| m.grantee == a.grantee && m.grantor == a.grantor)
        {
            Some(m) => {
                m.privs |= a.privs;
                m.grantable |= a.grantable;
            }
            None => merged.push(a),
        }
    }
    *acl = merged;
}

/// The object a GRANT or REVOKE names, for its sentences: `kind` as in
/// "permission denied for table t", `name` as the warnings quote it.
pub(crate) struct Target<'a> {
    pub kind: &'a str,
    pub name: &'a str,
    pub owner: &'a str,
}

impl Target<'_> {
    fn missing(&self) -> EngineError {
        EngineError::Unsupported(match self.kind {
            "function" => alloc::format!("function {} does not exist", self.name),
            "table" | "sequence" => alloc::format!("relation \"{}\" does not exist", self.name),
            kind => alloc::format!("{kind} \"{}\" does not exist", self.name),
        })
    }
}

impl Engine {
    /// A superuser, or a role that has `owner`'s privileges.
    pub(crate) fn acts_as_owner(&self, owner: &str) -> bool {
        self.is_superuser()
            || self
                .effective_users()
                .effective_roles(self.current_role())
                .iter()
                .any(|r| r.eq_ignore_ascii_case(owner))
    }

    /// PostgreSQL's refusal unless the current role may act as `owner`
    /// (`None`: the bootstrap superuser); `what` names the object as the
    /// message does (`function f`, `type s.t`).
    pub(crate) fn require_owner(
        &self,
        owner: Option<&str>,
        what: impl FnOnce() -> String,
    ) -> Result<(), EngineError> {
        let owner = String::from(RoleDirectory::of(self).owner_name(owner));
        if self.acts_as_owner(&owner) {
            return Ok(());
        }
        Err(EngineError::Unsupported(format!(
            "must be owner of {}",
            what()
        )))
    }

    /// What a GRANT or REVOKE by the current role may touch on `target`,
    /// whose list in force is `acl`, and the grantor it is recorded under.
    /// `None`: nothing to do, and a WARNING already said so.
    pub(crate) fn grant_authority(
        &mut self,
        target: &Target<'_>,
        acl: &[AclItem],
        mask: u16,
        grant: bool,
    ) -> Result<Option<(u16, String)>, EngineError> {
        if self.acts_as_owner(target.owner) {
            return Ok(Some((mask, String::from(target.owner))));
        }
        let roles = self.effective_users().effective_roles(self.current_role());
        if held(Some(acl), TABLE, target.owner, &roles) == 0 {
            return Err(EngineError::Unsupported(alloc::format!(
                "permission denied for {} {}",
                target.kind,
                target.name
            )));
        }
        let (none, some) = if grant {
            (
                "no privileges were granted",
                "not all privileges were granted",
            )
        } else {
            (
                "no privileges could be revoked",
                "not all privileges could be revoked",
            )
        };
        let passable = grantable(acl, &roles);
        if passable & mask == 0 {
            self.warning(alloc::format!("{none} for \"{}\"", target.name));
            return Ok(None);
        }
        if passable & mask != mask {
            self.warning(alloc::format!("{some} for \"{}\"", target.name));
        }
        Ok(Some((passable & mask, String::from(self.current_role()))))
    }

    /// GRANT or REVOKE on one object's list: write the default out if there
    /// is none, check who is asking, apply. `slot` finds the list by `key`.
    pub(crate) fn grant_on(
        &mut self,
        target: &Target<'_>,
        defaults: Defaults,
        change: &Change<'_>,
        key: &str,
        slot: Slot,
    ) -> Result<(), EngineError> {
        let current = slot(self, key).ok_or_else(|| target.missing())?.clone();
        let in_force = current.unwrap_or_else(|| defaults.list(target.owner));
        let Some((mask, grantor)) =
            self.grant_authority(target, &in_force, change.mask, change.grant)?
        else {
            return Ok(());
        };
        let mut next = in_force;
        edit(
            &mut next,
            mask,
            change.grantees,
            change.grant,
            change.grant_option,
            &grantor,
        );
        *slot(self, key).ok_or_else(|| target.missing())? = Some(next);
        Ok(())
    }
}

/// Where one kind of object keeps its list.
pub(crate) type Slot = for<'e> fn(&'e mut Engine, &str) -> Option<&'e mut Option<Vec<AclItem>>>;

/// One GRANT or REVOKE, as it applies to every object it names.
pub(crate) struct Change<'a> {
    pub mask: u16,
    pub grantees: &'a [String],
    pub grant: bool,
    pub grant_option: bool,
}

/// A GRANT naming a relation that is not there, in PostgreSQL's words: the
/// schema first, then the relation as it was written.
pub(crate) fn relation_missing(cat: &spg_storage::Catalog, key: &str) -> EngineError {
    let schema = spg_sql::namespace::schema_of(key);
    if !schema.is_empty() && spg_sql::namespace::is_qualified(key) && !cat.schema_exists(schema) {
        return crate::schema_acl::schema_missing(schema);
    }
    EngineError::Unsupported(alloc::format!(
        "relation \"{}\" does not exist",
        spg_sql::namespace::display_key(key)
    ))
}
