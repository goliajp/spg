//! `CREATE ROLE` / `CREATE USER`, and the attributes it shares with
//! `ALTER ROLE`.

use alloc::borrow::Cow;
use alloc::format;
use alloc::string::String;

use spg_sql::ast::{CreateUserStatement, RoleAttrs};

use crate::users::{self, RoleFlags};
use crate::{Engine, EngineError, QueryResult};

impl Engine {
    /// `base` with what `a` says on top. A connection limit below -1 is
    /// 22023, as on PostgreSQL.
    pub(crate) fn role_flags_with(
        &self,
        base: RoleFlags,
        a: &RoleAttrs,
    ) -> Result<RoleFlags, EngineError> {
        let raised = |sqlstate: &'static str, message: String| EngineError::Raised {
            sqlstate: Cow::Borrowed(sqlstate),
            message,
        };
        if let Some(n) = a.conn_limit.filter(|n| *n < -1) {
            return Err(raised("22023", format!("invalid connection limit: {n}")));
        }
        let valid_until = match &a.valid_until {
            None => base.valid_until,
            Some(t) => match crate::eval::cast::cast_value(
                spg_storage::Value::text(t.clone()),
                spg_sql::ast::CastTarget::Timestamptz,
            ) {
                Ok(spg_storage::Value::Timestamp(us)) => Some(us),
                Ok(other) => unreachable!("a timestamptz cast gave {other:?}"),
                Err(crate::eval::EvalError::TypeMismatch { detail }) => {
                    return Err(EngineError::Unsupported(detail));
                }
                Err(e) => return Err(EngineError::Eval(e)),
            },
        };
        Ok(RoleFlags {
            createdb: a.createdb.unwrap_or(base.createdb),
            createrole: a.createrole.unwrap_or(base.createrole),
            replication: a.replication.unwrap_or(base.replication),
            bypassrls: a.bypassrls.unwrap_or(base.bypassrls),
            conn_limit: a.conn_limit.unwrap_or(base.conn_limit),
            valid_until,
        })
    }

    pub(crate) fn exec_create_user(
        &mut self,
        s: &CreateUserStatement,
    ) -> Result<QueryResult, EngineError> {
        let role = users::Role::parse(&s.role)
            .ok_or_else(|| EngineError::Unsupported(format!("invalid role: {:?}", s.role)))?;
        // SPG's own `ROLE 'admin'` still means superuser
        let admin = matches!(role, users::Role::Admin);
        let superuser = s.attrs.superuser.unwrap_or(admin);
        let base = if admin {
            RoleFlags::ALL
        } else {
            RoleFlags::NONE
        };
        let flags = self.role_flags_with(base, &s.attrs)?;
        self.check_create_role(superuser, &flags)?;
        if s.name.starts_with("pg_") {
            return Err(EngineError::Unsupported(format!(
                "role name \"{}\" is reserved DETAIL: Role names starting with \"pg_\" are reserved.",
                s.name
            )));
        }
        // a role a CREATEROLE role makes is the maker's to administer
        let maker = (!self.is_superuser()).then(|| String::from(self.current_role()));
        // the server installs an RNG; without one the salt comes from the name
        let salt = self.salt_fn.map_or_else(
            || {
                let mut s_bytes = [0u8; 16];
                let digest = spg_crypto::hash(s.name.as_bytes());
                s_bytes.copy_from_slice(&digest[..16]);
                s_bytes
            },
            |f| f(),
        );
        if self.effective_users().contains(&s.name) {
            return Err(EngineError::Unsupported(format!(
                "role \"{}\" already exists",
                s.name
            )));
        }
        // a role made without a password gets an unguessable one, so no
        // record ever carries an empty credential
        let password = if s.password.is_empty() {
            hex_of(&spg_crypto::hash(&salt)[..16])
        } else {
            s.password.clone()
        };
        // `create_user`, not `users.create`: it also derives the SCRAM verifier
        self.create_user(&s.name, &password, role, salt)
            .map_err(|e| EngineError::Unsupported(format!("CREATE USER: {e}")))?;
        // the wire tells a real account from a group role by whether a
        // password was declared, not by whether the record has one
        let users = self.role_ddl_users_mut();
        users.set_password_declared(&s.name, !s.password.is_empty());
        users.set_attributes(
            &s.name,
            s.attrs.login.unwrap_or(s.is_user),
            s.attrs.inherit.unwrap_or(true),
            superuser,
        );
        users.set_flags(&s.name, flags);
        if let Some(m) = maker {
            let o = users::MemberOpts {
                admin: true,
                inherit: false,
                set: false,
            };
            users.set_member_grant(&s.name, &m, "", o);
        }
        Ok(QueryResult::CommandOk {
            affected: 1,
            modified_catalog: true,
        })
    }
}

fn hex_of(bytes: &[u8]) -> String {
    use core::fmt::Write as _;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}
