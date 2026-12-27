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
    /// The session answers a client of the PostgreSQL protocol, which reads
    /// no MySQL zero date whatever dialect the session speaks.
    pub postgresql_client: bool,
}

/// An image a log record cannot hold.
#[derive(Debug)]
pub enum ImageTooLarge {
    /// A parameter's name or value is 4 GiB or longer.
    Parameter,
    /// There are more parameters than a `u32` counts.
    Count,
}

const FLAG_MYSQL: u8 = 1;
const FLAG_BACKSLASH: u8 = 1 << 1;
const FLAG_STRICT: u8 = 1 << 2;
const FLAG_ANSI_QUOTES: u8 = 1 << 3;
const FLAG_FULL_GROUP_BY: u8 = 1 << 4;
const FLAG_POSTGRESQL_CLIENT: u8 = 1 << 5;

impl SessionImage {
    /// Session `id` and its image as a log holds them: `[u32 LE id][u8
    /// flags][u32 LE n]`, then `n` parameters, each `[u32 LE len][name]
    /// [u32 LE len][value]`.
    ///
    /// # Errors
    /// [`ImageTooLarge`] when a length does not fit its field.
    pub fn encode(&self, id: u32) -> Result<Vec<u8>, ImageTooLarge> {
        let mut out = Vec::new();
        out.extend_from_slice(&id.to_le_bytes());
        let mut flags = 0u8;
        for (on, bit) in [
            (self.speaks_mysql, FLAG_MYSQL),
            (self.backslash_escapes, FLAG_BACKSLASH),
            (self.mysql_strict, FLAG_STRICT),
            (self.mysql_ansi_quotes, FLAG_ANSI_QUOTES),
            (self.mysql_only_full_group_by, FLAG_FULL_GROUP_BY),
            (self.postgresql_client, FLAG_POSTGRESQL_CLIENT),
        ] {
            if on {
                flags |= bit;
            }
        }
        out.push(flags);
        let n = u32::try_from(self.params.len()).map_err(|_| ImageTooLarge::Count)?;
        out.extend_from_slice(&n.to_le_bytes());
        for s in self.params.iter().flat_map(|(k, v)| [k, v]) {
            let len = u32::try_from(s.len()).map_err(|_| ImageTooLarge::Parameter)?;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(s.as_bytes());
        }
        Ok(out)
    }

    /// What [`Self::encode`] wrote, read back; `None` when `payload` is
    /// anything else.
    #[must_use]
    pub fn decode(payload: &[u8]) -> Option<(u32, Self)> {
        fn word(b: &[u8]) -> Option<(u32, &[u8])> {
            let (n, rest) = b.split_first_chunk::<4>()?;
            Some((u32::from_le_bytes(*n), rest))
        }
        fn text(b: &[u8]) -> Option<(String, &[u8])> {
            let (n, rest) = word(b)?;
            let (s, rest) = rest.split_at_checked(n as usize)?;
            Some((String::from(core::str::from_utf8(s).ok()?), rest))
        }
        let (id, rest) = word(payload)?;
        let (flags, rest) = rest.split_first()?;
        let (n, mut rest) = word(rest)?;
        let mut params = Vec::new();
        for _ in 0..n {
            let (name, after) = text(rest)?;
            let (value, after) = text(after)?;
            params.push((name, value));
            rest = after;
        }
        let image = Self {
            params,
            speaks_mysql: flags & FLAG_MYSQL != 0,
            backslash_escapes: flags & FLAG_BACKSLASH != 0,
            mysql_strict: flags & FLAG_STRICT != 0,
            mysql_ansi_quotes: flags & FLAG_ANSI_QUOTES != 0,
            mysql_only_full_group_by: flags & FLAG_FULL_GROUP_BY != 0,
            postgresql_client: flags & FLAG_POSTGRESQL_CLIENT != 0,
        };
        rest.is_empty().then_some((id, image))
    }
}

impl crate::Engine {
    /// How many times the image of the calling thread's session has
    /// changed: the same number in one session is the same image.
    #[must_use]
    pub fn session_settings_gen(&self) -> u64 {
        self.sess().settings_gen
    }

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
            postgresql_client: s.reader.postgresql,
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

    /// 9.2.0 — session `id`'s settings outside its open transaction, as
    /// its handle last published them — for a server handing the session
    /// to a follower or a backup while it lives in another connection's
    /// handle. `None` for a session no handle has published.
    #[must_use]
    pub fn published_session_image(&self, id: u32) -> Option<SessionImage> {
        self.shared.session_images.lock().get(&id).cloned()
    }

    /// 9.2.0 — publish the image of every session of this handle whose
    /// settings changed since it was last published. Run when the handle
    /// leaves a section; every change happens inside one.
    pub(crate) fn publish_session_images(&mut self) {
        let changed: Vec<u32> = self
            .sessions
            .iter()
            .flatten()
            .filter(|e| e.bag.settings_gen != e.bag.published_gen)
            .map(|e| e.id)
            .collect();
        if changed.is_empty() {
            return;
        }
        let own = self.current_session();
        for id in changed {
            self.set_current_session(id);
            let image = self.session_image_before(self.open_tx_of_session(id));
            let bag = self.sess_mut();
            bag.published_gen = bag.settings_gen;
            self.shared.session_images.lock().insert(id, image);
        }
        self.set_current_session(own);
    }

    /// The transaction session `id` has open on this handle, if any.
    fn open_tx_of_session(&self, id: u32) -> Option<TxId> {
        self.tx_catalogs
            .iter()
            .find(|(_, st)| st.session == id)
            .map(|(tx, _)| *tx)
    }

    /// A debug build's check that nothing changed a session's image
    /// without counting it: a published image that no longer matches the
    /// session, while the count says nothing changed, is a change a
    /// backup or a follower would silently miss.
    #[cfg(debug_assertions)]
    pub(crate) fn check_published_session_images(&mut self) {
        let unchanged: Vec<u32> = self
            .sessions
            .iter()
            .flatten()
            .filter(|e| e.bag.settings_gen == e.bag.published_gen)
            .map(|e| e.id)
            .collect();
        if unchanged.is_empty() {
            return;
        }
        let own = self.current_session();
        for id in unchanged {
            self.set_current_session(id);
            let now = self.session_image_before(self.open_tx_of_session(id));
            let published = self.shared.session_images.lock().get(&id).cloned();
            assert_eq!(
                published.as_ref(),
                Some(&now),
                "session {id}'s settings changed without `sess_settings_mut` counting it"
            );
        }
        self.set_current_session(own);
    }

    /// Make the session the calling thread acts for the one `image`
    /// describes, and everything derived from it current.
    pub fn restore_session_image(&mut self, image: &SessionImage) {
        let s = self.sess_settings_mut();
        s.session_params =
            alloc::collections::BTreeMap::from_iter(image.params.iter().cloned()).into();
        s.speaks_mysql = image.speaks_mysql;
        s.backslash_escapes = image.backslash_escapes;
        s.mysql_strict = image.mysql_strict;
        s.mysql_ansi_quotes = image.mysql_ansi_quotes;
        s.mysql_only_full_group_by = image.mysql_only_full_group_by;
        s.reader.postgresql = image.postgresql_client;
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
        inputs: crate::StatementInputs,
        sql: &str,
    ) -> Result<QueryResult, EngineError> {
        self.replay_with_inputs(inputs, |e| e.execute_in(sql, tx))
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The bytes every log a server wrote holds an image as.
    #[test]
    fn session_image_bytes_are_the_servers() {
        let image = SessionImage {
            params: alloc::vec![("a".into(), "b".into())],
            speaks_mysql: true,
            mysql_strict: true,
            ..SessionImage::default()
        };
        let bytes = [
            7, 0, 0, 0, 5, 1, 0, 0, 0, 1, 0, 0, 0, b'a', 1, 0, 0, 0, b'b',
        ];
        assert_eq!(image.encode(7).unwrap(), bytes);
        assert_eq!(SessionImage::decode(&bytes), Some((7, image)));
        assert_eq!(SessionImage::decode(&bytes[..bytes.len() - 1]), None);
        assert_eq!(SessionImage::decode(&[&bytes[..], &[0]].concat()), None);
    }

    /// A client of the PostgreSQL protocol is bit 5; an image written
    /// before the bit existed reads as another client's.
    #[test]
    fn a_postgresql_client_is_bit_five() {
        let image = SessionImage {
            speaks_mysql: true,
            postgresql_client: true,
            ..SessionImage::default()
        };
        let bytes = [3, 0, 0, 0, 0x21, 0, 0, 0, 0];
        assert_eq!(image.encode(3).unwrap(), bytes);
        assert_eq!(SessionImage::decode(&bytes), Some((3, image)));
        let older = SessionImage::decode(&[3, 0, 0, 0, 1, 0, 0, 0, 0])
            .unwrap()
            .1;
        assert!(older.speaks_mysql && !older.postgresql_client);
    }
}
