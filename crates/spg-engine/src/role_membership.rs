//! `GRANT role TO member` and `REVOKE role FROM member`: who may, which
//! grantor the row is recorded under, and what a revoke takes with it.

use alloc::borrow::Cow;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::RoleGrantOpts;

use crate::users::MemberOpts;
use crate::{Engine, EngineError, QueryResult};

fn raised(sqlstate: &'static str, message: String) -> EngineError {
    EngineError::Raised {
        sqlstate: Cow::Borrowed(sqlstate),
        message,
    }
}

impl Engine {
    /// The name a grantor is shown by; the empty grantor is the bootstrap
    /// superuser.
    fn grantor_name(&self, grantor: &str) -> String {
        String::from(
            crate::role_directory::RoleDirectory::of(self)
                .owner_name(Some(grantor).filter(|g| !g.is_empty())),
        )
    }

    /// The grantor a GRANT or REVOKE of `role` by the current role is
    /// recorded under: the bootstrap superuser for a superuser, else the
    /// role through which the current one holds ADMIN.
    fn membership_grantor(&self, role: &str, by: Option<&str>) -> Result<String, EngineError> {
        let users = self.effective_users();
        if let Some(by) = by {
            let bootstrap = self.role_is_superuser(by);
            if !bootstrap && !users.has_admin(by, role) {
                return Err(EngineError::Unsupported(format!(
                    "permission denied to grant privileges as role \"{by}\" DETAIL: \
                     The grantor must have the ADMIN option on role \"{role}\"."
                )));
            }
            return Ok(if bootstrap {
                String::new()
            } else {
                String::from(by)
            });
        }
        if self.is_superuser() {
            return Ok(String::new());
        }
        // the current role itself, else a role whose privileges it inherits
        let me = self.current_role();
        if users.member_grant_admin_by(me, role) {
            return Ok(String::from(me));
        }
        users
            .effective_roles(me)
            .into_iter()
            .find(|r| users.member_grant_admin_by(r, role))
            .ok_or_else(|| raised("XX000", String::from("no possible grantors")))
    }

    pub(crate) fn exec_role_membership(
        &mut self,
        roles: &[String],
        members: &[String],
        grant: bool,
        opts: &RoleGrantOpts,
    ) -> Result<QueryResult, EngineError> {
        // PUBLIC (the empty name) is not a role one can be a member of
        for r in roles.iter().chain(members) {
            self.acl_check_role_exists(if r.is_empty() { "public" } else { r })?;
        }
        let by = opts.granted_by.as_ref().map(|r| self.role_named_by(r));
        for r in roles {
            self.check_role_membership(r, grant)?;
            let grantor = self.membership_grantor(r, by.as_deref())?;
            for m in members {
                if grant {
                    self.grant_membership(r, m, &grantor, opts)?;
                } else {
                    self.revoke_membership(r, m, &grantor, opts)?;
                }
            }
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: true,
        })
    }

    fn grant_membership(
        &mut self,
        role: &str,
        member: &str,
        grantor: &str,
        opts: &RoleGrantOpts,
    ) -> Result<(), EngineError> {
        let users = self.effective_users();
        if role == member
            || users
                .memberships_of_transitive(role)
                .contains(&member.to_ascii_lowercase())
        {
            return Err(raised(
                "0LP01",
                format!("role \"{role}\" is a member of role \"{member}\""),
            ));
        }
        let said = opts.admin.is_some() || opts.inherit.is_some() || opts.set.is_some();
        let had = users.member_grant(role, member, grantor);
        if had.is_some() && !said {
            let by = self.grantor_name(grantor);
            self.notice(format!(
                "role \"{member}\" has already been granted membership in role \"{role}\" by role \"{by}\""
            ));
            return Ok(());
        }
        let base = had.unwrap_or(MemberOpts {
            admin: false,
            inherit: users.get(member).is_none_or(|r| r.inherit),
            set: true,
        });
        let o = MemberOpts {
            admin: opts.admin.unwrap_or(base.admin),
            inherit: opts.inherit.unwrap_or(base.inherit),
            set: opts.set.unwrap_or(base.set),
        };
        self.role_ddl_users_mut()
            .set_member_grant(role, member, grantor, o);
        Ok(())
    }

    fn revoke_membership(
        &mut self,
        role: &str,
        member: &str,
        grantor: &str,
        opts: &RoleGrantOpts,
    ) -> Result<(), EngineError> {
        let Some(had) = self.effective_users().member_grant(role, member, grantor) else {
            let by = self.grantor_name(grantor);
            self.warning(format!(
                "role \"{member}\" has not been granted membership in role \"{role}\" by role \"{by}\""
            ));
            return Ok(());
        };
        let whole = opts.admin.is_none() && opts.inherit.is_none() && opts.set.is_none();
        if (whole || opts.admin.is_some()) && had.admin {
            let dependents = self.rows_granted_by(role, member);
            if !dependents.is_empty() && !opts.cascade {
                return Err(raised(
                    "2BP01",
                    String::from(
                        "dependent privileges exist\nHINT:  Use CASCADE to revoke them too.",
                    ),
                ));
            }
            for (m, g) in dependents {
                self.role_ddl_users_mut().drop_member_grant(role, &m, &g);
            }
        }
        let users = self.role_ddl_users_mut();
        if whole {
            users.drop_member_grant(role, member, grantor);
        } else {
            let o = MemberOpts {
                admin: had.admin && opts.admin.is_none(),
                inherit: had.inherit && opts.inherit.is_none(),
                set: had.set && opts.set.is_none(),
            };
            users.set_member_grant(role, member, grantor, o);
        }
        Ok(())
    }

    /// The rows of `role` that `grantor`'s ADMIN made, and the ones those
    /// made in turn: (member, grantor) pairs.
    fn rows_granted_by(&self, role: &str, grantor: &str) -> Vec<(String, String)> {
        let users = self.effective_users();
        let mut out: Vec<(String, String)> = Vec::new();
        let mut queue = alloc::vec![String::from(grantor)];
        while let Some(g) = queue.pop() {
            for (m, r, by, o) in users.grants() {
                if r == role && by == g && !out.iter().any(|(om, og)| om == m && og == by) {
                    out.push((String::from(m), String::from(by)));
                    if o.admin {
                        queue.push(String::from(m));
                    }
                }
            }
        }
        out
    }
}
