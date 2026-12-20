//! What a MySQL trigger's body runs in: the `sql_mode`, character set and
//! collation of the session that made it, whatever the session that fires
//! it speaks or has set, and the privileges of its definer. A division by
//! zero or a value cut short is an error when that `sql_mode` is strict,
//! under INSERT IGNORE too, and a warning it gives is gone as it ends.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{SetValue, Statement};
use spg_sql::mysql_trigger::Definer;
use spg_storage::{FunctionDef, MysqlTrigger, Value, priv_bits};

use crate::mysql_denial::DEFINER_KEY;
use crate::trigger_reads::TriggerReader;
use crate::{Engine, EngineError};

const DEFINER_DIAGNOSTIC: &str = "spg.trigger_definer_diagnostic";

/// The settings a trigger keeps, as a routine's `SET` clauses.
pub(super) fn settings(m: &MysqlTrigger, definer: Option<&Definer>) -> Vec<String> {
    let account = definer.map_or_else(
        || m.definer.clone(),
        |d| alloc::format!("'{}'@'{}'", d.user, d.host),
    );
    // sql_mode first: the others are read under it
    [
        ("sql_mode", &m.sql_mode),
        ("character_set_client", &m.character_set_client),
        ("collation_connection", &m.collation_connection),
        (DEFINER_DIAGNOSTIC, &account),
    ]
    .iter()
    .map(|(name, value)| alloc::format!("{name}={value}"))
    .collect()
}

pub(super) fn definer(m: &MysqlTrigger) -> Option<Definer> {
    use spg_sql::lexer::Token;

    let account = spg_sql::lexer::tokenize_stored(&m.definer).ok()?;
    let [
        Token::QuotedIdent(user),
        Token::At,
        Token::QuotedIdent(host),
        Token::Eof,
    ] = account.as_slice()
    else {
        return None;
    };
    Some(Definer {
        user: user.clone(),
        host: host.clone(),
    })
}

/// The `sql_mode` of the MySQL trigger `fd`, in upper case.
pub(super) fn mode_of(fd: &FunctionDef) -> String {
    (fd.config.first())
        .and_then(|c| c.strip_prefix("sql_mode="))
        .unwrap_or_default()
        .to_ascii_uppercase()
}

/// While it lives, the body's conditions are the trigger's own.
pub(super) struct Conditions(
    #[allow(dead_code)] crate::mysql_div_zero::Entered,
    #[allow(dead_code)] crate::mysql_truncation::Body,
);

impl Conditions {
    pub(super) fn enter(mode: &str) -> Self {
        let strict = mode.contains("STRICT_");
        let raises = strict && mode.contains("ERROR_FOR_DIVISION_BY_ZERO");
        Self(
            crate::mysql_div_zero::enter_body(raises, Some(mode)),
            crate::mysql_truncation::enter_body(strict),
        )
    }
}

impl Engine {
    pub(super) fn authorize_mysql_trigger_activation(
        &self,
        table: &str,
    ) -> Result<(), EngineError> {
        // Committed SQL keeps its original authorization decision during replay.
        if crate::replay_mode::active() {
            return Ok(());
        }
        self.acl_require(table, priv_bits::TRIGGER)
    }

    pub(crate) fn require_mysql_trigger_account(
        &self,
        fd: &FunctionDef,
    ) -> Result<(), EngineError> {
        if crate::replay_mode::active()
            || fd.owner.as_deref().is_some_and(|u| self.role_is_defined(u))
        {
            return Ok(());
        }
        let password_logins = self
            .effective_users()
            .iter()
            .any(|(_, r)| r.has_credentials());
        if fd.owner.is_some()
            && !password_logins
            && crate::host::hba().is_none_or(|file| file.rules.is_empty())
        {
            return Ok(());
        }
        let account = fd
            .config
            .iter()
            .filter_map(|c| c.split_once('='))
            .find_map(|(key, value)| (key == DEFINER_DIAGNOSTIC).then_some(value))
            .expect("MySQL trigger functions carry a definer diagnostic");
        Err(super::refused(alloc::format!(
            "The user specified as a definer ({account}) does not exist"
        )))
    }

    /// A trigger's reader in the session `fd` runs in.
    pub(crate) fn in_mysql_trigger(
        mut self,
        fd: &FunctionDef,
        users: alloc::sync::Arc<crate::users::UserStore>,
    ) -> Self {
        self.world.users = users;
        self.set_mysql_dialect(true);
        for (name, value) in fd.config.iter().filter_map(|c| c.split_once('=')) {
            if name != DEFINER_DIAGNOSTIC {
                self.set_session_param(String::from(name), SetValue::String(String::from(value)));
            }
        }
        // The firing path checks whether the session may stand in for a missing account.
        if let Some(definer) = &fd.owner
            && definer != self.current_role()
            && self.role_is_defined(definer)
        {
            for key in [crate::session::CURRENT_ROLE_KEY, DEFINER_KEY] {
                (self.sess_mut().session_params).insert(String::from(key), definer.clone());
            }
        }
        self
    }

    /// `DEFINER = …`, else the session's account; another's is a superuser's to name.
    pub(super) fn trigger_definer(
        &mut self,
        named: Option<Definer>,
    ) -> Result<Definer, EngineError> {
        let mine = self.session_user();
        let Some(definer) = named else {
            return Ok(Definer {
                user: String::from(mine),
                host: String::from("%"),
            });
        };
        if definer.user != mine && !self.is_superuser() {
            return Err(super::refused(
                "Access denied; you need (at least one of) the SUPER or SET_ANY_DEFINER \
                 privilege(s) for this operation"
                    .into(),
            ));
        }
        if !self.role_exists(&definer.user) {
            let (user, host) = (&definer.user, &definer.host);
            let message = alloc::format!(
                "The user specified as a definer ('{user}'@'{host}') does not exist"
            );
            self.mysql_note(1449, message);
        }
        Ok(definer)
    }

    /// Refuses a body whose definer may not write `column`, or read the
    /// columns of NEW and OLD it is set from; a query in it is checked as it runs.
    fn require_trigger_definer(
        &self,
        (table, column): (&str, &str),
        reads: &[(String, String)],
    ) -> Result<(), EngineError> {
        if self.is_superuser() {
            return Ok(());
        }
        let read = reads.iter().map(|(_, c)| (c.as_str(), priv_bits::SELECT));
        for (column, wanted) in [(column, priv_bits::UPDATE)].into_iter().chain(read) {
            let held = self.acl_require_write_columns(table, &[String::from(column)], wanted);
            if held.is_err() {
                return Err(self.column_denied((table, column), wanted));
            }
        }
        Ok(())
    }
}

impl TriggerReader {
    /// What `select`, the value `fd` assigns to `column` of `table`, answers
    /// in the trigger's session; `reads` are the columns of NEW and OLD in it.
    pub(super) fn mysql_value(
        &self,
        fd: &FunctionDef,
        at: (&str, &str),
        reads: &[(String, String)],
        select: &mut Statement,
    ) -> Result<Value<'static>, EngineError> {
        let engine = (self.mysql_engine(fd)).expect("the caller took a reader for `fd`");
        engine.require_trigger_definer(at, reads)?;
        engine.preprocess(select);
        engine.rewrite_for_run(select);
        (self.value_in(engine, &fd.name, select)).map_err(crate::triggers::trigger_error_to_engine)
    }
}

#[cfg(test)]
mod tests {
    use crate::{Engine, EngineError};

    #[test]
    fn trigger_activation_requires_a_trigger_grant_on_the_target_table() {
        let mut engine = Engine::new();
        for sql in [
            "CREATE ROLE trigger_editor",
            "CREATE TABLE observations (id int)",
            "CREATE TABLE readings (id int)",
            "GRANT SELECT ON observations TO trigger_editor",
            "GRANT TRIGGER ON readings TO trigger_editor",
            "SET ROLE trigger_editor",
        ] {
            engine.execute(sql).unwrap();
        }
        engine.set_mysql_dialect(true);

        assert!(engine.active_catalog().get_by_key("readings").is_some());
        engine
            .authorize_mysql_trigger_activation("readings")
            .unwrap();
        let denied = engine
            .authorize_mysql_trigger_activation("observations")
            .unwrap_err();
        assert!(matches!(denied, EngineError::Unsupported(message)
            if message.starts_with("TRIGGER command denied to user ")
                && message.ends_with(" for table 'observations'")));
    }
}
