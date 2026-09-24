//! v7.39 (round 222) — LISTEN / NOTIFY delivery. Was accept-and-drop
//! since v7.37.17; now notifications are real: LISTEN subscribes the
//! session, NOTIFY queues on the transaction and delivers at COMMIT
//! (PG semantics: transactional, deduplicated within the tx, dropped
//! at ROLLBACK; immediate under autocommit), and the wire layer drains
//! [`Engine::take_notifications`] into 'A' NotificationResponse
//! messages after each statement. Delivery is same-process (the
//! engine's session-state architecture wall, like `session_params`):
//! every pgwire connection shares the engine, so a NOTIFY from one
//! connection reaches a LISTEN from another at the next statement
//! boundary. Idle-connection push (no statement in flight) is not
//! implemented — psycopg2 / libpq poll patterns receive on their next
//! interaction.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{EngineError, QueryResult};

impl crate::Engine {
    /// Drain committed notifications as (channel, payload), whoever they
    /// are for. An embedded host has one session, so all of them are its
    /// own; a host with several uses [`Engine::take_routed_notifications`].
    pub fn take_notifications(&mut self) -> Vec<(String, String)> {
        core::mem::take(&mut *self.shared.delivered_notifies.lock())
            .into_iter()
            .map(|n| (n.channel, n.payload))
            .collect()
    }

    /// 9.2.0 — drain committed notifications with their sender and the
    /// sessions that are to receive them. PostgreSQL delivers a
    /// notification only to the backends LISTENing on its channel, and
    /// names the backend that sent it; 9.1.0 handed every one to every
    /// connection and named the receiver.
    pub fn take_routed_notifications(&mut self) -> Vec<crate::RoutedNotification> {
        core::mem::take(&mut *self.shared.delivered_notifies.lock())
    }

    /// Hand (channel, payload) to every session LISTENing on the channel.
    fn deliver_notification(&mut self, channel: String, payload: String) {
        let listeners: Vec<u32> = self
            .shared
            .listeners
            .lock()
            .get(&channel)
            .map(|ids| ids.iter().copied().collect())
            .unwrap_or_default();
        if listeners.is_empty() {
            return;
        }
        let sender = self.session_id();
        self.shared
            .delivered_notifies
            .lock()
            .push(crate::RoutedNotification {
                channel,
                payload,
                sender,
                listeners,
            });
    }

    /// COMMIT boundary — release this session's pending notifications.
    pub(crate) fn notifies_on_commit(&mut self) {
        let pending = core::mem::take(&mut self.sess_mut().tx_pending_notifies);
        for (ch, payload) in pending {
            self.deliver_notification(ch, payload);
        }
    }

    /// ROLLBACK boundary — this session's aborted notifications vanish.
    /// 9.2.0 — take this session off the routing of `channels`.
    pub(crate) fn unlisten_shared(&self, channels: impl IntoIterator<Item = String>) {
        let me = self.session_id();
        let mut listeners = self.shared.listeners.lock();
        for c in channels {
            if let Some(ids) = listeners.get_mut(&c) {
                ids.remove(&me);
                if ids.is_empty() {
                    listeners.remove(&c);
                }
            }
        }
    }

    pub(crate) fn notifies_on_rollback(&mut self) {
        self.sess_mut().tx_pending_notifies.clear();
    }

    pub(crate) fn exec_listen(&mut self, channel: String) -> Result<QueryResult, EngineError> {
        let me = self.session_id();
        self.shared
            .listeners
            .lock()
            .entry(channel.clone())
            .or_default()
            .insert(me);
        self.sess_mut().listen_channels.insert(channel);
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        })
    }

    pub(crate) fn exec_unlisten(
        &mut self,
        channel: Option<String>,
    ) -> Result<QueryResult, EngineError> {
        match channel {
            Some(c) => {
                self.unlisten_shared(core::iter::once(c.clone()));
                self.sess_mut().listen_channels.remove(&c);
            }
            None => {
                let all = core::mem::take(&mut self.sess_mut().listen_channels);
                self.unlisten_shared(all);
            }
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        })
    }

    pub(crate) fn exec_notify(
        &mut self,
        channel: String,
        payload: Option<String>,
    ) -> Result<QueryResult, EngineError> {
        let payload = payload.unwrap_or_default();
        // THIS connection's transaction. `in_transaction()` is true when any
        // connection holds one, which held an autocommit NOTIFY back as
        // though it were inside a block — and nothing ever released it.
        let in_own_tx = self
            .current_tx
            .is_some_and(|tx| self.tx_catalogs.contains_key(&tx));
        if in_own_tx {
            // PG deduplicates identical (channel, payload) pairs within one
            // transaction.
            let pending = &mut self.sess_mut().tx_pending_notifies;
            if !pending.iter().any(|(c, p)| *c == channel && *p == payload) {
                pending.push((channel, payload));
            }
        } else {
            // Autocommit: immediate delivery.
            self.deliver_notification(channel, payload);
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        })
    }
}
