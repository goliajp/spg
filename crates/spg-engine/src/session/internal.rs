//! The settings a session keeps that are the engine's own: who it is, what
//! it is doing, the database it is on. They share the map a `SET` writes, so
//! a transaction keeps or undoes them and a log's session record carries
//! them. No statement reads or writes one: it is told what PostgreSQL 18.6
//! says of a parameter it does not know. The engine's own writes (`SET ROLE`,
//! a login, a transaction's end) go to the map without asking here.

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::Ordering;

use spg_sql::ast::{SetValue, Statement};

use crate::eval::EvalContext;
use crate::{Engine, EngineError};

/// The setting `key` names, without the scope of a MySQL `@@global.` one.
fn unscoped(key: &str) -> &str {
    (key.strip_prefix("@@").and_then(|k| k.split_once('.'))).map_or(key, |(_, name)| name)
}

/// The database a session is on.
pub(crate) const DATABASE_KEY: &str = "spg.database";

/// Present in a PostgreSQL session while a stored default applies.
const DEFAULT_KEY: &str = "__spg_default";

/// Whether `key` (lower case) names a setting of the engine's own. A dotted
/// name is a client's to make up, as in PostgreSQL, but for these.
pub(crate) fn is_internal(key: &str) -> bool {
    let key = unscoped(key);
    match key.split_once('.') {
        None => key.starts_with("__spg"),
        Some(("spg", _)) => matches!(
            key,
            DATABASE_KEY
                | crate::mysql_denial::DEFINER_KEY
                | crate::mysql_denial::DEFINER_DIAGNOSTIC
        ),
        Some(_) => false,
    }
}

/// `config`'s `name=value` entries but the engine's own.
pub(crate) fn shown(config: &[String]) -> impl Iterator<Item = &String> {
    (config.iter())
        .filter(|e| !is_internal(&crate::routine_settings::entry_name(e).to_ascii_lowercase()))
}

/// What `ALTER ROLE / DATABASE … SET` recorded, as `pg_db_role_setting` lists
/// it; `None` for nothing to show.
pub(crate) fn shown_defaults(params: &[(String, String)]) -> Option<Vec<Option<String>>> {
    let shown: Vec<_> = (params.iter())
        .filter(|(k, _)| !is_internal(k))
        .map(|(k, v)| (crate::system_catalog::canonical_guc_name(k), v))
        .map(|(k, v)| Some(alloc::format!("{k}={v}")))
        .collect();
    (!shown.is_empty()).then_some(shown)
}

/// Which of the engine's own settings a session's statements may name. Taken
/// from the engine with the session's settings, and kept with every copy of
/// them: where an expression is evaluated there may be no engine to ask.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) enum OwnSettings {
    /// A client's.
    #[default]
    Refused,
    /// A program the engine is embedded in names the database it is on.
    Database,
    /// A statement a log replays was allowed when it committed.
    All,
}

impl OwnSettings {
    /// Whether the setting `key` (lower case) is refused.
    fn refuse(self, key: &str) -> bool {
        is_internal(key)
            && match self {
                Self::Refused => true,
                Self::Database => key != DATABASE_KEY,
                Self::All => false,
            }
    }
}

/// The session's own value of `key` (lower case), as an expression in `ctx`
/// may read it.
pub(crate) fn shown_to<'a>(ctx: &EvalContext<'a>, key: &str) -> Option<&'a String> {
    let value = ctx.session_gucs?.get(key)?;
    let refused = ctx.own_settings.refuse(key);
    (!refused).then_some(value)
}

impl Engine {
    /// Every session of this engine, of its handles and of their copies is a
    /// network client's: none is the program's own, whatever its login's name.
    #[doc(hidden)]
    pub fn set_serves_clients(&mut self) {
        self.shared.serves_clients.store(true, Ordering::Relaxed);
    }

    /// [`Self::set_serves_clients`], for a copy that reads as `of` does. Never
    /// takes the mark back.
    pub(crate) fn serve_as(&mut self, of: &Engine) {
        if of.shared.serves_clients.load(Ordering::Relaxed) {
            self.set_serves_clients();
        }
    }

    /// [`Self::apply_server_defaults`], answering why each default left out
    /// was: a PostgreSQL client is warned of them.
    #[doc(hidden)]
    pub fn apply_defaults(
        &mut self,
        boot: &[(String, String)],
        database: &str,
        role: &str,
    ) -> Vec<EngineError> {
        let mut scopes = [("", ""), (database, ""), ("", role), (database, role)]
            .map(|(d, r)| (String::from(d), String::from(r)))
            .to_vec();
        // a session on no named database has two scopes, not four
        scopes.dedup();
        let stored = self.active_catalog().db_role_settings();
        let stored = scopes.iter().filter_map(|s| stored.get(s)).flatten();
        let defaults: Vec<_> = boot.iter().chain(stored).cloned().collect();
        // asked once, and of the port: a stored `sql_mode` changes the dialect
        let s = self.sess();
        let past_rights = !s.speaks_mysql || s.reader.postgresql;
        (defaults.into_iter())
            .filter_map(|(name, value)| self.apply_default(name, value, past_rights).err())
            .collect()
    }

    /// Run as the statement itself, never as text made of it: the name is
    /// whatever its writer put in quotes. A superuser's setting stored for a
    /// role that may not set it applies, as in PostgreSQL 18.6
    /// (`past_rights`); a MySQL client takes only what its own role may set.
    fn apply_default(
        &mut self,
        name: String,
        value: String,
        past_rights: bool,
    ) -> Result<(), EngineError> {
        let stmt = Statement::SetParameter {
            name,
            value: SetValue::String(value),
            local: false,
        };
        if past_rights {
            let params = &mut self.sess_settings_mut().session_params;
            params.insert(String::from(DEFAULT_KEY), String::new());
        }
        let applied = self.execute_prepared(stmt, &[]).map(|_| ());
        self.sess_settings_mut().session_params.remove(DEFAULT_KEY);
        applied
    }

    /// Refuse a value the setting `name` cannot take. Of a stored default the
    /// names of objects are not looked up, as when it was stored.
    pub(crate) fn validate_setting(&self, name: &str, value: &str) -> Result<(), EngineError> {
        if self.applies_default() {
            return crate::guc_values::validate_stored(name, value).map(|_| ());
        }
        crate::guc_values::validate(name, value)
    }

    /// Whether the setting being applied is a stored default of a PostgreSQL
    /// session.
    pub(crate) fn applies_default(&self) -> bool {
        self.sess().session_params.contains_key(DEFAULT_KEY)
    }

    /// What the session's statements may name now.
    pub(crate) fn own_settings(&self) -> OwnSettings {
        if crate::replay_mode::active() {
            OwnSettings::All
        } else if self.is_host_session() {
            OwnSettings::Database
        } else {
            OwnSettings::Refused
        }
    }

    /// The refusal of the setting `key` (lower case) to a statement, when it
    /// is the engine's own.
    pub(crate) fn internal_setting_refusal(&self, key: &str) -> Option<String> {
        if !is_internal(key) || !self.own_settings().refuse(key) {
            return None;
        }
        let key = unscoped(key);
        let s = self.sess();
        Some(if s.speaks_mysql && !s.reader.postgresql {
            alloc::format!("Unknown system variable '{key}'")
        } else {
            alloc::format!("unrecognized configuration parameter \"{key}\"")
        })
    }

    pub(crate) fn require_not_internal(&self, name: &str) -> Result<(), EngineError> {
        match self.internal_setting_refusal(&name.to_ascii_lowercase()) {
            None => Ok(()),
            Some(message) => Err(EngineError::Raised {
                sqlstate: "42704".into(),
                message,
            }),
        }
    }

    /// The session's own value of `name`, as `SHOW` may read it.
    pub(crate) fn shown_param(&self, name: &str) -> Option<&str> {
        let refused = self.internal_setting_refusal(&name.to_ascii_lowercase());
        self.session_param(name).filter(|_| refused.is_none())
    }

    /// An embedded engine nobody logged in to, driven by the program it is in.
    fn is_host_session(&self) -> bool {
        !self.shared.serves_clients.load(Ordering::Relaxed)
            && !self.session_is_authenticated()
            && self.login_user() == crate::session::LOGIN_ROLE
    }
}
