//! `SET ROLE` and `SET SESSION AUTHORIZATION`. Both are settings: a
//! transaction that rolls back takes them back, `SET LOCAL` lasts until it
//! ends, and `RESET ALL` leaves them alone.

use alloc::string::String;

use spg_sql::ast::SetValue;

use crate::session::{CURRENT_ROLE_KEY, SESSION_USER_KEY};
use crate::{Engine, EngineError, QueryResult};

/// The login a `SET SESSION AUTHORIZATION` stepped away from; absent while
/// the session user is the login.
pub(crate) const LOGIN_USER_KEY: &str = "__spg_login_user";

impl Engine {
    /// Has `SET SESSION AUTHORIZATION` made the session user someone else?
    pub(crate) fn session_authorization_switched(&self) -> bool {
        self.sess().session_params.contains_key(LOGIN_USER_KEY)
    }

    /// The login, whoever the session user is now.
    pub(crate) fn login_user(&self) -> String {
        let p = &self.sess().session_params;
        String::from(
            p.get(LOGIN_USER_KEY)
                .map_or_else(|| self.session_user(), String::as_str),
        )
    }

    /// A `SET LOCAL` statement a client sends outside a transaction block
    /// lasts only as long as itself, and says so. One a body runs is in the
    /// statement's implicit transaction and lasts until that ends.
    pub(crate) fn warn_local_outside_block(&mut self, local: bool) {
        let shallow = self.sess().routine_depth == 0 && self.trigger_depth() == 0;
        let top = (cfg!(not(feature = "std")) || shallow) && !crate::routine_settings::in_frame();
        if local && top && self.own_open_tx().is_none() {
            self.warning(String::from(
                "SET LOCAL can only be used in transaction blocks",
            ));
        }
    }

    /// One internal setting, through the path a `SET` takes so a
    /// transaction keeps or undoes it; `None` clears it.
    fn put_setting(&mut self, key: &str, value: Option<String>, local: bool) {
        let v = value.map_or(SetValue::Default, SetValue::String);
        match (local, &v) {
            (true, _) => self.set_local_param(String::from(key), v),
            (false, SetValue::Default) => self.clear_param_in_session(key),
            (false, _) => self.set_param_in_session(String::from(key), v),
        }
    }

    pub(crate) fn exec_set_role(
        &mut self,
        role: Option<String>,
        local: bool,
    ) -> Result<QueryResult, EngineError> {
        self.warn_local_outside_block(local);
        if let Some(name) = &role {
            self.check_role_setting_names_a_role(name)?;
            self.check_set_role(name)?;
        }
        self.put_setting(CURRENT_ROLE_KEY, role, local);
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        })
    }

    /// The session user becomes `role` (the login, for `None`), and so does
    /// the current user. Only a login that is a superuser may name anyone
    /// but itself.
    pub(crate) fn exec_set_session_authorization(
        &mut self,
        role: Option<String>,
        local: bool,
    ) -> Result<QueryResult, EngineError> {
        self.warn_local_outside_block(local);
        let login = self.login_user();
        let target = role.unwrap_or_else(|| login.clone());
        self.check_role_setting_names_a_role(&target)?;
        let login_is_superuser = !self.session_is_authenticated() || self.role_is_superuser(&login);
        if target != login && !login_is_superuser {
            return Err(EngineError::Unsupported(alloc::format!(
                "permission denied to set session authorization \"{target}\""
            )));
        }
        let away = (target != login).then(|| login.clone());
        self.put_setting(LOGIN_USER_KEY, away, local);
        self.put_setting(SESSION_USER_KEY, Some(target), local);
        self.put_setting(CURRENT_ROLE_KEY, None, local);
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        })
    }

    /// Whether a statement reads here as it would on a session nothing was
    /// set on: no parameter, role, search path or database of its own, no
    /// temporary object or user variable, the PostgreSQL dialect. A read
    /// answered off a bare catalog snapshot is right only then.
    #[must_use]
    pub fn reads_as_fresh_session(&self) -> bool {
        let s = self.sess();
        s.session_params.is_empty()
            && !s.speaks_mysql
            && s.temp_tables.is_empty()
            && s.temp_views.is_empty()
            && s.temp_sequences.is_empty()
            && s.user_vars.is_empty()
    }

    /// `DISCARD ALL`'s first half: back to the login, with no role set.
    pub(crate) fn reset_session_authorization(&mut self) {
        let login = self.login_user();
        let params = &mut self.sess_settings_mut().session_params;
        params.remove(LOGIN_USER_KEY);
        params.remove(CURRENT_ROLE_KEY);
        params.insert(String::from(SESSION_USER_KEY), login);
    }
}
