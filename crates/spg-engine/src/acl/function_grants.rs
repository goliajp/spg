//! `GRANT … ON FUNCTION`: a user function or aggregate by its own list, and
//! a built-in one as on PostgreSQL 18.6, owned by the bootstrap superuser,
//! who grants in its name, with a list each database keeps for itself,
//! starting from the built-in's default.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{GrantObject, GrantStatement, RoutineKind};
use spg_storage::{AclItem, priv_bits};

use super::builtin_functions::builtin_default_acl;
use super::list::{self, Change};
use super::priv_from_word;
use crate::role_directory::RoleDirectory;
use crate::{Engine, EngineError};

/// A built-in a GRANT names: its number and its bare name.
pub(crate) struct Builtin {
    pub oid: u32,
    pub bare: String,
}

/// What one name in the list reaches.
enum Named {
    Function(String),
    Aggregate(String),
    Builtin(Builtin),
}

fn word(kind: RoutineKind) -> &'static str {
    match kind {
        RoutineKind::Procedure => "procedure",
        _ => "function",
    }
}

/// A name the GRANT finds nothing for.
fn missing(kind: RoutineKind, name: &str, sig: Option<&[String]>) -> EngineError {
    match (kind, sig) {
        (RoutineKind::Procedure, Some(types)) => EngineError::Unsupported(alloc::format!(
            "procedure {}({}) does not exist",
            spg_sql::namespace::display_key(name),
            shown_types(types)
        )),
        (_, None) => wrong_kind(kind, name, None),
        _ => crate::drop_routine::function_missing(name, sig),
    }
}

/// A name the GRANT's word does not fit: with a signature, not of that
/// kind; a bare name, not found among that kind.
fn wrong_kind(kind: RoutineKind, name: &str, sig: Option<&[String]>) -> EngineError {
    let shown = spg_sql::namespace::display_key(name);
    EngineError::Unsupported(match sig {
        Some(types) => alloc::format!("{shown}({}) is not a {}", shown_types(types), word(kind)),
        None => alloc::format!("could not find a {} named \"{shown}\"", word(kind)),
    })
}

fn shown_types(types: &[String]) -> String {
    let shown: Vec<String> = types
        .iter()
        .map(|t| crate::drop_routine::shown_type(t))
        .collect();
    shown.join(", ")
}

impl Engine {
    /// `GRANT … ON FUNCTION`.
    pub(super) fn exec_grant_functions_or_all_tables(
        &mut self,
        g: &GrantStatement,
        grantees: &[String],
        grant: bool,
    ) -> Result<crate::QueryResult, EngineError> {
        for r in grantees {
            self.acl_check_role_exists(r)?;
        }
        if let GrantObject::Functions { kind, names } = &g.object {
            let mut mask = 0u16;
            if g.privileges.is_empty() {
                mask = priv_bits::ALL_FUNCTION;
            } else {
                for p in &g.privileges {
                    mask |= if p.word.eq_ignore_ascii_case("ALL") {
                        priv_bits::ALL_FUNCTION
                    } else {
                        priv_from_word(&p.word).ok_or_else(|| {
                            EngineError::Unsupported(alloc::format!(
                                "unrecognized privilege type \"{}\"",
                                p.word.to_ascii_lowercase()
                            ))
                        })?
                    };
                }
            }
            // a GRANT names one overload: by its signature, or an unambiguous name
            let mut keys = Vec::new();
            for (n, sig) in names {
                let sig = sig.as_deref();
                // a bare name under PROCEDURE is looked for among procedures,
                // and no aggregate or built-in is one
                let others = !(*kind == RoutineKind::Procedure && sig.is_none());
                let named = match self.routine_key(n, sig)? {
                    Some(k) => Some(Named::Function(k)),
                    None if !others => None,
                    None => match self.aggregate_for_grant(n, sig)? {
                        Some(k) => Some(Named::Aggregate(k)),
                        None => self.builtin_for_grant(n, sig)?.map(Named::Builtin),
                    },
                };
                let named = named.ok_or_else(|| missing(*kind, n, sig))?;
                if !self.fits(*kind, &named) {
                    return Err(wrong_kind(*kind, n, sig));
                }
                keys.push(named);
            }
            let change = Change {
                mask,
                grantees,
                grant,
                grant_option: g.grant_option,
            };
            for named in &keys {
                match named {
                    Named::Function(k) => self.acl_apply_function(k, &change)?,
                    Named::Aggregate(k) => self.acl_apply_aggregate(k, &change)?,
                    Named::Builtin(b) => self.acl_apply_builtin_function(b, &change)?,
                }
            }
        }
        Ok(crate::QueryResult::CommandOk {
            affected: 0,
            modified_catalog: true,
        })
    }

    /// Whether the GRANT's word fits what a name reaches: only a procedure
    /// is one, and `ROUTINE` takes either.
    fn fits(&self, kind: RoutineKind, named: &Named) -> bool {
        let procedure = match named {
            Named::Function(k) => (self.active_catalog().function_by_key(k))
                .is_some_and(crate::procedure::is_procedure),
            _ => false,
        };
        match kind {
            RoutineKind::Routine => true,
            RoutineKind::Function => !procedure,
            RoutineKind::Procedure => procedure,
        }
    }

    /// The built-in function or aggregate `name(args)` names, if any.
    pub(crate) fn builtin_for_grant(
        &self,
        name: &str,
        args: Option<&[String]>,
    ) -> Result<Option<Builtin>, EngineError> {
        let Some((oid, _)) = crate::system_catalog::builtin_routine(name, args)? else {
            return Ok(None);
        };
        Ok(Some(Builtin {
            oid: u32::try_from(oid).unwrap_or(0),
            bare: spg_sql::namespace::bare_of(name).to_ascii_lowercase(),
        }))
    }

    fn builtin_owner(&self) -> String {
        String::from(RoleDirectory::of(self).owner_name(None))
    }

    /// The list in force on built-in `oid`, called `bare`, in this database.
    fn builtin_list(&self, oid: u32, bare: &str) -> Vec<AclItem> {
        match self.active_catalog().object_acl_of(b'f', oid) {
            Some(a) => a.to_vec(),
            None => builtin_default_acl(bare, &self.builtin_owner()),
        }
    }

    /// What `roles` hold on built-in `oid`, and what they may pass on.
    pub(crate) fn builtin_privs(&self, oid: u32, bare: &str, roles: &BTreeSet<String>) -> u16 {
        let acl = self.builtin_list(oid, bare);
        list::held(Some(&acl), list::FUNCTION, "", roles)
    }

    pub(crate) fn builtin_grantable(&self, oid: u32, bare: &str, roles: &BTreeSet<String>) -> u16 {
        list::grantable(&self.builtin_list(oid, bare), roles)
    }

    pub(crate) fn acl_apply_builtin_function(
        &mut self,
        b: &Builtin,
        change: &Change<'_>,
    ) -> Result<(), EngineError> {
        let owner = self.builtin_owner();
        let in_force = self.builtin_list(b.oid, &b.bare);
        let target = list::Target {
            kind: "function",
            name: &b.bare,
            owner: &owner,
        };
        let (mask, grantor) =
            self.grant_authority(&target, &in_force, change.mask, change.grant)?;
        let mut next = in_force;
        let grantees = change.grantees;
        list::edit(
            &mut next,
            mask,
            grantees,
            change.grant,
            change.grant_option,
            &grantor,
        );
        (self.active_catalog_mut()).set_builtin_function_acl(b.oid, &b.bare, next);
        Ok(())
    }
}
