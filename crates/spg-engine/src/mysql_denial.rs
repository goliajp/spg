//! A table privilege refused to a MySQL session, in MySQL 9.7's words:
//! `SELECT command denied to user 'a'@'localhost' for table 't1'`, errno
//! 1142. It names the privilege that is missing (a JOIN refused on its
//! second table says SELECT for that table), the login with the client's
//! host, and the table without its database.

use alloc::string::String;

use spg_storage::priv_bits;

use crate::{Engine, EngineError};

impl Engine {
    /// The refusal of `wanted` on the table or view `table`: PostgreSQL's
    /// sentence for its kind, or MySQL's on a MySQL session.
    pub(crate) fn relation_denied(&self, table: &str, wanted: u16) -> EngineError {
        if !self.sess().speaks_mysql {
            return if self.view_oid(table).is_some() {
                crate::view_acl::view_denied(table)
            } else {
                crate::acl::table_denied(table)
            };
        }
        EngineError::Unsupported(alloc::format!(
            "{} command denied to user '{}'@'{}' for table '{}'",
            privilege_name(wanted),
            self.session_user(),
            self.client_host(),
            spg_sql::namespace::relname(table)
        ))
    }

    /// The host part MySQL gives the login: the client's address, or
    /// `localhost` for a session with no socket.
    pub(crate) fn client_host(&self) -> String {
        self.client_address()
            .unwrap_or_else(|| String::from("localhost"))
    }
}

/// MySQL's name for the privilege: TRUNCATE needs its DROP.
fn privilege_name(wanted: u16) -> &'static str {
    [
        (priv_bits::SELECT, "SELECT"),
        (priv_bits::INSERT, "INSERT"),
        (priv_bits::UPDATE, "UPDATE"),
        (priv_bits::DELETE, "DELETE"),
        (priv_bits::TRUNCATE, "DROP"),
        (priv_bits::REFERENCES, "REFERENCES"),
        (priv_bits::TRIGGER, "TRIGGER"),
    ]
    .iter()
    .find(|(bit, _)| wanted & bit != 0)
    .map_or("SELECT", |(_, name)| name)
}
