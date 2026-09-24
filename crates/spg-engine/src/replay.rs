//! 9.2.0 — what a host needs to write a log that replays the way the
//! statements ran, and to replay it.
//!
//! A statement-level log replayed on ONE session in file order is only
//! the original execution when there was only one connection. With
//! several, a statement ran in its own connection's session (search path,
//! time zone, temporary tables) and its own connection's transaction, and
//! both have to be restored on replay. Measured on the published 9.1.0:
//! one connection's ROLLBACK, replayed, rolled back another connection's
//! committed INSERT; a transaction that never committed was committed by
//! the next COMMIT in the file; and one connection's `SET search_path`
//! moved every later connection's tables into its schema.
//!
//! The host records, for each connection, an image of its session when
//! it first writes ([`Engine::session_image`]), and tags every statement
//! with the session and whether it ran inside that session's transaction.
//! Replay restores the image ([`Engine::restore_session_image`]) and runs
//! each statement in its session and, when tagged so, in the transaction
//! the session has open ([`Engine::replay_statement_in`]).

use alloc::string::String;
use alloc::vec::Vec;

use crate::{EngineError, QueryResult, TxId};

/// Everything a session carries that decides what its statements mean,
/// other than what later statements in the log set themselves.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionImage {
    /// Every session parameter, including those the connection's startup
    /// packet and `ALTER ROLE / DATABASE … SET` put there, and the
    /// session user.
    pub params: Vec<(String, String)>,
    /// The session speaks MySQL.
    pub speaks_mysql: bool,
    /// A backslash in a string literal is an escape.
    pub backslash_escapes: bool,
    /// MySQL `sql_mode` carries a STRICT_ flag.
    pub mysql_strict: bool,
    /// MySQL `sql_mode` carries ANSI_QUOTES.
    pub mysql_ansi_quotes: bool,
    /// MySQL `sql_mode` carries ONLY_FULL_GROUP_BY.
    pub mysql_only_full_group_by: bool,
}

impl crate::Engine {
    /// The image of the session the calling thread acts for.
    #[must_use]
    pub fn session_image(&self) -> SessionImage {
        let s = self.sess();
        SessionImage {
            params: s
                .session_params
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            speaks_mysql: s.speaks_mysql,
            backslash_escapes: s.backslash_escapes,
            mysql_strict: s.mysql_strict,
            mysql_ansi_quotes: s.mysql_ansi_quotes,
            mysql_only_full_group_by: s.mysql_only_full_group_by,
        }
    }

    /// 9.2.0 — the image of session `id` as it stands outside transaction
    /// `tx` (its settings before the transaction changed any; see
    /// `transaction::TxGucs`), for a server handing the session to a
    /// follower or a backup whose copy of the log starts inside that
    /// transaction. The calling thread's own session is current again
    /// afterwards.
    pub fn session_image_outside(&mut self, id: u32, tx: Option<crate::TxId>) -> SessionImage {
        let own = self.current_session();
        self.set_current_session(id);
        let image = self.session_image_before(tx);
        self.set_current_session(own);
        image
    }

    /// 9.2.0 — the image of the calling thread's session as it stands
    /// outside transaction `tx`: what a copy of the log that replays the
    /// transaction's records after it has to start from, so that a
    /// ROLLBACK there restores what it restores here.
    #[must_use]
    pub fn session_image_before(&self, tx: Option<crate::TxId>) -> SessionImage {
        let mut image = self.session_image();
        if let Some(g) = tx.and_then(|t| self.tx_gucs.get(&t)) {
            image.params = g
                .before()
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
        }
        image
    }

    /// Make the session the calling thread acts for the one `image`
    /// describes, and everything derived from it current.
    pub fn restore_session_image(&mut self, image: &SessionImage) {
        let s = self.sess_mut();
        s.session_params = image.params.iter().cloned().collect();
        s.speaks_mysql = image.speaks_mysql;
        s.backslash_escapes = image.backslash_escapes;
        s.mysql_strict = image.mysql_strict;
        s.mysql_ansi_quotes = image.mysql_ansi_quotes;
        s.mysql_only_full_group_by = image.mysql_only_full_group_by;
        s.plan_cache.clear();
        self.refresh_render_style();
        self.refresh_name_folding();
        self.refresh_database();
        self.refresh_search_path();
    }

    /// [`Engine::replay_statement`] inside transaction slot `tx` — the
    /// transaction the statement originally ran in.
    ///
    /// # Errors
    /// Whatever executing `sql` raises.
    pub fn replay_statement_in(
        &mut self,
        tx: TxId,
        at_micros: i64,
        random_state: u64,
        sql: &str,
    ) -> Result<QueryResult, EngineError> {
        self.replay_with_inputs(at_micros, random_state, |e| e.execute_in(sql, tx))
    }

    /// The `BEGIN` that opens a transaction like the one open in slot `tx`
    /// — its isolation level, access mode and deferrability — or `None`
    /// when no transaction is open there.
    ///
    /// A log that wrote a bare `BEGIN` replayed a REPEATABLE READ or
    /// read-only transaction as a READ COMMITTED read-write one.
    #[must_use]
    pub fn begin_statement_text(&self, tx: TxId) -> Option<String> {
        if !self.tx_catalogs.contains_key(&tx) {
            return None;
        }
        let s = self.sess();
        let mut text = alloc::format!(
            "BEGIN ISOLATION LEVEL {} {}",
            s.current_isolation_level.as_pg_str().to_ascii_uppercase(),
            if s.current_tx_read_only {
                "READ ONLY"
            } else {
                "READ WRITE"
            }
        );
        if s.current_tx_deferrable {
            text.push_str(" DEFERRABLE");
        }
        Some(text)
    }

    /// Whether the transaction open in slot `tx` has frozen its view of
    /// the data (REPEATABLE READ, SERIALIZABLE). Such a transaction sees
    /// the database as it was at that moment, so a log has to mark where
    /// the moment was.
    #[must_use]
    pub fn tx_view_is_frozen(&self, tx: TxId) -> bool {
        self.tx_catalogs
            .get(&tx)
            .is_some_and(|st| st.cached_snapshot.is_some())
    }
}
