//! Privileges on configuration parameters, as on PostgreSQL 18.6: `GRANT
//! SET / ALTER SYSTEM ON PARAMETER`, the check every way of changing a
//! parameter makes, and what `has_parameter_privilege` and
//! `pg_parameter_acl` read. A parameter only a superuser may set takes a
//! superuser or SET on it; ALTER SYSTEM takes a superuser or ALTER SYSTEM
//! on it, whatever the parameter.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::GrantStatement;
use spg_storage::{Row, Value, priv_bits};

use crate::acl::list::{self, Change, Defaults, Target};
use crate::role_directory::RoleDirectory;
use crate::{Engine, EngineError, QueryResult};

/// A parameter's list before it is granted on: its owner, the bootstrap
/// superuser, holds both privileges.
const PARAMETER: Defaults = Defaults {
    owner: priv_bits::ALL_PARAMETER,
    public: 0,
    public_first: false,
};

/// How a parameter is being changed.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Via {
    /// SET, SET LOCAL, `set_config`, RESET, ALTER ROLE / DATABASE SET.
    Set,
    AlterSystem,
}

/// Present in the session while the connection's startup settings apply,
/// the one time a backend-level parameter may be set.
const STARTUP_KEY: &str = "__spg_startup";

fn denied(name: &str) -> EngineError {
    EngineError::Unsupported(alloc::format!(
        "permission denied to set parameter \"{name}\""
    ))
}

impl Engine {
    fn parameter_owner(&self) -> String {
        String::from(RoleDirectory::of(self).owner_name(None))
    }

    /// What `roles` hold on the parameter `name` (lower case).
    pub(crate) fn parameter_privs(&self, name: &str, roles: &BTreeSet<String>) -> u16 {
        let owner = self.parameter_owner();
        let acl = self.active_catalog().parameter_acl(name);
        list::held(acl, PARAMETER, &owner, roles)
    }

    /// Refuse a change of the parameter `name` this session may not make.
    pub(crate) fn check_parameter_change(&self, name: &str, via: Via) -> Result<(), EngineError> {
        let key = name.to_ascii_lowercase();
        let context = crate::guc_catalog::guc_context(&key);
        match (via, context) {
            // ALTER SYSTEM writes the file a restart or reload reads
            (Via::AlterSystem, Some("postmaster" | "sighup" | "backend" | "superuser-backend")) => {
            }
            _ => {
                if let Some(msg) = self.reject_unsettable_guc(&key) {
                    return Err(EngineError::Unsupported(msg));
                }
            }
        }
        let starting = self.sess().session_params.contains_key(STARTUP_KEY);
        if via == Via::Set && !starting && matches!(context, Some("backend" | "superuser-backend"))
        {
            return Err(EngineError::Unsupported(alloc::format!(
                "parameter \"{key}\" cannot be set after connection start"
            )));
        }
        let needs = match via {
            Via::AlterSystem => priv_bits::ALTER_SYSTEM,
            Via::Set if matches!(context, Some("superuser" | "superuser-backend")) => {
                priv_bits::SET
            }
            Via::Set => return Ok(()),
        };
        if self.is_superuser() {
            return Ok(());
        }
        let roles = self.effective_users().effective_roles(self.current_role());
        if self.parameter_privs(&key, &roles) & needs == 0 {
            return Err(denied(&key));
        }
        Ok(())
    }

    /// Apply the settings a connection asked for at startup, as SET does;
    /// the first one refused is the error.
    pub fn apply_startup_settings(
        &mut self,
        settings: &[(String, String)],
    ) -> Result<(), EngineError> {
        self.sess_settings_mut()
            .session_params
            .insert(String::from(STARTUP_KEY), String::new());
        let applied = settings.iter().try_for_each(|(name, value)| {
            let stmt = spg_sql::ast::Statement::SetParameter {
                name: name.clone(),
                value: spg_sql::ast::SetValue::String(value.clone()),
                local: false,
            };
            self.execute_prepared(stmt, &[]).map(|_| ())
        });
        self.sess_settings_mut().session_params.remove(STARTUP_KEY);
        applied
    }

    /// GRANT or REVOKE on parameters.
    pub(crate) fn exec_grant_parameters(
        &mut self,
        g: &GrantStatement,
        names: &[String],
        grantees: &[String],
        grant: bool,
    ) -> Result<QueryResult, EngineError> {
        let mut mask = 0u16;
        for p in &g.privileges {
            mask |= match p.word.to_ascii_uppercase().as_str() {
                "ALL" => priv_bits::ALL_PARAMETER,
                "SET" => priv_bits::SET,
                "ALTER SYSTEM" => priv_bits::ALTER_SYSTEM,
                w if crate::acl::priv_from_word(w).is_some() => {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "invalid privilege type {w} for parameter"
                    )));
                }
                _ => {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "unrecognized privilege type \"{}\"",
                        p.word.to_ascii_lowercase()
                    )));
                }
            };
        }
        if g.privileges.is_empty() {
            mask = priv_bits::ALL_PARAMETER;
        }
        for name in names {
            let custom = name.contains('.');
            if !custom && crate::guc_catalog::guc_context(name).is_none() {
                return Err(EngineError::Unsupported(alloc::format!(
                    "unrecognized configuration parameter \"{name}\""
                )));
            }
        }
        for r in grantees {
            self.acl_check_role_exists(r)?;
        }
        let change = Change {
            mask,
            grantees,
            grant,
            grant_option: g.grant_option,
        };
        let owner = self.parameter_owner();
        for name in names {
            let in_force = self
                .active_catalog()
                .parameter_acl(name)
                .map_or_else(|| PARAMETER.list(&owner), <[_]>::to_vec);
            let target = Target {
                kind: "parameter",
                name,
                owner: &owner,
            };
            let Some((mask, grantor)) =
                self.grant_authority(&target, &in_force, change.mask, change.grant)?
            else {
                continue;
            };
            let mut next = in_force;
            list::edit(
                &mut next,
                mask,
                grantees,
                grant,
                change.grant_option,
                &grantor,
            );
            // back to the default, the row goes
            let acl = (next != PARAMETER.list(&owner)).then_some(next);
            self.active_catalog_mut().set_parameter_acl(name, acl);
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: true,
        })
    }

    /// `pg_parameter_acl`'s rows.
    pub(crate) fn parameter_acl_rows(&self) -> Vec<Row<'static>> {
        self.active_catalog()
            .parameter_acls()
            .into_iter()
            .map(|(oid, name, acl)| {
                Row::new(alloc::vec![
                    Value::BigInt(i64::from(oid)),
                    Value::text(String::from(name)),
                    list::render(Some(acl)).map_or(Value::Null, list::acl_value),
                ])
            })
            .collect()
    }
}
