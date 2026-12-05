// pedantic doc_markdown flags the embedded wire-format spec block and a handful of proper nouns;
// allowing at the module level keeps the spec readable.
#![allow(clippy::doc_markdown)]

//! The subscriptions, the receive side of logical replication, kept in the
//! snapshot envelope's trailer. The engine holds their state; the server
//! runs a worker for each enabled one.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::CreateSubscriptionStatement;
use spg_storage::{ColumnSchema, DataType, Row, Value};

use crate::{Engine, EngineError, QueryResult};

mod alter;
mod catalog;
mod codec;
mod options;

pub(crate) use catalog::synth_pg_subscription;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subscription {
    pub conn_str: String,
    pub publications: Vec<String>,
    pub enabled: bool,
    /// The publisher's master-WAL offset applied through.
    pub last_received_pos: u64,
    /// `None` for `slot_name = NONE`; the subscription's name by default.
    pub slot_name: Option<String>,
    /// The database it was made in, `None` for the datadir's own.
    pub database: Option<String>,
    /// Which tables it receives, and the refreshes asked of it.
    pub sync: TableSync,
}

/// A subscription's tables, as PostgreSQL keeps them in
/// `pg_subscription_rel`, and the refreshes that change them. A refresh
/// is done by the worker, with the publisher: the tables the publications
/// cover now join (their rows copied first when `copy` says so) and those
/// they no longer cover leave.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TableSync {
    /// Each table by catalog key, with the publisher position its rows
    /// were copied at (0: not copied, its changes received from the
    /// subscription's own position). `None` for a subscription made
    /// before 9.2.0, which receives whatever its publications cover
    /// when its worker connects and never copies.
    pub tables: Option<BTreeMap<String, u64>>,
    /// Refreshes asked for (an enabled CREATE asks for the first) and done.
    pub requested: u64,
    pub done: u64,
    /// Whether the last refresh asked for copies its new tables' rows.
    pub copy: bool,
}

impl TableSync {
    /// A refresh is still to be done.
    #[must_use]
    pub fn pending(&self) -> bool {
        self.requested > self.done
    }

    pub(crate) fn ask(&mut self, copy: bool) {
        // one made before 9.2.0 has received its tables' changes all
        // along: they join without a copy
        self.copy = copy && self.tables.is_some();
        self.tables.get_or_insert_with(BTreeMap::new);
        self.requested += 1;
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Subscriptions {
    inner: BTreeMap<String, Subscription>,
}

#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SubscriptionError {
    DuplicateName(String),
    Corrupt(String),
}

impl Subscriptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.inner.len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    pub fn contains(&self, name: &str) -> bool {
        self.inner.contains_key(name)
    }

    pub fn get(&self, name: &str) -> Option<&Subscription> {
        self.inner.get(name)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &Subscription)> {
        self.inner.iter()
    }

    pub fn create(&mut self, name: String, sub: Subscription) -> Result<(), SubscriptionError> {
        if self.inner.contains_key(&name) {
            return Err(SubscriptionError::DuplicateName(name));
        }
        self.inner.insert(name, sub);
        Ok(())
    }

    pub fn drop(&mut self, name: &str) -> bool {
        self.inner.remove(name).is_some()
    }

    /// v6.1.4 — update the worker's last-applied master-WAL
    /// offset. Called by the subscription worker after each apply
    /// batch. Returns false when the subscription was dropped
    /// between when the worker fetched the record and when this
    /// call landed (so the worker can shut down cleanly).
    /// The worker did the refresh numbered `done`: the subscription's tables
    /// are now `tables`. Returns false for a subscription dropped meanwhile.
    pub fn synced(&mut self, name: &str, tables: BTreeMap<String, u64>, done: u64) -> bool {
        let Some(s) = self.inner.get_mut(name) else {
            return false;
        };
        s.sync.tables = Some(tables);
        s.sync.done = s.sync.done.max(done);
        true
    }

    pub fn update_last_received_pos(&mut self, name: &str, pos: u64) -> bool {
        if let Some(s) = self.inner.get_mut(name) {
            // Monotone: ignore stale updates (a future restart resuming from a sidecar may send an
            // older pos than the live worker has already passed).
            if pos > s.last_received_pos {
                s.last_received_pos = pos;
            }
            true
        } else {
            false
        }
    }
}

impl Engine {
    /// v6.1.4 — `SHOW SUBSCRIPTIONS` row materialisation. Returns
    /// `(name, conn_str, publications, enabled, last_received_pos)`
    /// ordered by subscription name. The `publications` column is
    /// the comma-joined list ("p1, p2") for ergonomic SHOW output;
    /// callers wanting structured access read `Engine::subscriptions`.
    pub(crate) fn exec_show_subscriptions(&self) -> QueryResult {
        let columns = alloc::vec![
            ColumnSchema::new("name", DataType::Text, false),
            ColumnSchema::new("conn_str", DataType::Text, false),
            ColumnSchema::new("publications", DataType::Text, false),
            ColumnSchema::new("enabled", DataType::Bool, false),
            ColumnSchema::new("last_received_pos", DataType::BigInt, false),
        ];
        let rows: Vec<Row<'static>> = self
            .world
            .subscriptions
            .iter()
            .map(|(name, sub)| {
                Row::new(alloc::vec![
                    Value::text(name.clone()),
                    Value::text(sub.conn_str.clone()),
                    Value::text(sub.publications.join(", ")),
                    Value::Bool(sub.enabled),
                    Value::BigInt(i64::try_from(sub.last_received_pos).unwrap_or(i64::MAX)),
                ])
            })
            .collect();
        QueryResult::Rows { columns, rows }
    }

    /// `CREATE SUBSCRIPTION`; the server starts the worker of an enabled one.
    pub(crate) fn exec_create_subscription(
        &mut self,
        s: CreateSubscriptionStatement,
    ) -> Result<QueryResult, EngineError> {
        let options = options::Options::read(&s.name, &s.options)?;
        alter::check_conninfo(&s.conn_str)?;
        // the subscriptions are not undone with a transaction: refused in one
        self.require_no_transaction_block("CREATE SUBSCRIPTION")?;
        let mut sync = TableSync::default();
        // one an older release logged received what its publications
        // covered, uncopied, and goes on that way
        if !crate::replay_mode::older_release() {
            sync.tables = Some(BTreeMap::new());
            if options.connect {
                sync.ask(options.copies);
            }
        }
        let sub = Subscription {
            conn_str: s.conn_str,
            publications: s.publications,
            enabled: options.enabled,
            last_received_pos: 0,
            slot_name: options.slot_name,
            database: self.active_catalog().effective_database(),
            sync,
        };
        self.world
            .subscriptions
            .create(s.name, sub)
            .map_err(|e| EngineError::Unsupported(alloc::format!("CREATE SUBSCRIPTION: {e:?}")))?;
        if !options.connect {
            self.warning(String::from(
                "subscription was created, but is not connected\n\
                 HINT:  To initiate replication, you must manually create the replication slot, \
                 enable the subscription, and refresh the subscription.",
            ));
        }
        Ok(QueryResult::CommandOk {
            affected: 1,
            modified_catalog: true,
        })
    }

    /// v6.1.4 — `DROP SUBSCRIPTION`. Silent no-op when the name
    /// doesn't exist (PG-compatible). The associated worker is
    /// torn down by spg-server when it observes the catalog
    /// change at the next snapshot or via the engine's
    /// subscriptions accessor (the worker polls the catalog on
    /// reconnect; v6.1.5's filter-side will tighten this to an
    /// explicit signal).
    pub(crate) fn exec_drop_subscription(
        &mut self,
        name: &str,
        if_exists: bool,
    ) -> Result<QueryResult, EngineError> {
        if self.world.subscriptions.contains(name) {
            self.require_no_transaction_block("DROP SUBSCRIPTION")?;
        }
        let removed = self.world.subscriptions.drop(name);
        if removed {
            let kind = spg_storage::NonTableKind::Subscription;
            self.active_catalog_mut().clear_object_owner(kind, name);
        }
        if !removed && !if_exists {
            return Err(EngineError::Raised {
                sqlstate: "42704".into(),
                message: alloc::format!("subscription \"{name}\" does not exist"),
            });
        }
        Ok(QueryResult::CommandOk {
            affected: usize::from(removed),
            modified_catalog: removed,
        })
    }

    /// `ALTER SUBSCRIPTION name OWNER TO role`, by its owner.
    pub(crate) fn set_subscription_owner(
        &mut self,
        name: &str,
        role: &str,
    ) -> Result<(), EngineError> {
        if !self.world.subscriptions.contains(name) {
            return Err(EngineError::Raised {
                sqlstate: "42704".into(),
                message: alloc::format!("subscription \"{name}\" does not exist"),
            });
        }
        let kind = spg_storage::NonTableKind::Subscription;
        let owner = self
            .active_catalog()
            .object_owner(kind, name)
            .map(String::from);
        self.require_owner(owner.as_deref(), || alloc::format!("subscription {name}"))?;
        self.require_can_set_role(role)?;
        self.active_catalog_mut().set_object_owner(kind, name, role);
        Ok(())
    }

    /// v6.1.4 — read access to the subscription catalog. Used by
    /// the subscription worker (read its own row to find its
    /// publications + last applied position), by SHOW SUBSCRIPTIONS,
    /// and by e2e tests asserting state directly.
    pub fn subscriptions(&self) -> &Subscriptions {
        &self.world.subscriptions
    }

    /// v6.1.4 — write access to `last_received_pos`. Worker
    /// calls this after each apply batch (under the engine's
    /// write-lock). Returns `false` when the subscription was
    /// dropped between when the worker received the record and
    /// when this call landed.
    pub fn subscription_advance(&mut self, name: &str, pos: u64) -> bool {
        self.world.subscriptions.update_last_received_pos(name, pos)
    }

    /// The worker did refresh `done`; see [`Subscriptions::synced`].
    pub fn subscription_synced(
        &mut self,
        name: &str,
        tables: BTreeMap<String, u64>,
        done: u64,
    ) -> bool {
        self.world.subscriptions.synced(name, tables, done)
    }

    /// The catalog keys of the tables `publications` cover (those this
    /// server has), sorted.
    #[must_use]
    pub fn published_table_keys(&self, publications: &[String]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for name in publications {
            if let Some(p) = self.publication(name) {
                out.extend(self.published_tables(&p).into_iter().map(|(k, _)| k));
            }
        }
        out.sort();
        out.dedup();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    fn mk(
        name: &str,
        host: &str,
        pubs: &[&str],
        enabled: bool,
        pos: u64,
    ) -> (String, Subscription) {
        (
            name.to_string(),
            Subscription {
                conn_str: alloc::format!("host=127.0.0.1 port={host}"),
                publications: pubs.iter().map(|s| (*s).to_string()).collect(),
                enabled,
                last_received_pos: pos,
                slot_name: Some(name.to_string()),
                database: None,
                sync: TableSync::default(),
            },
        )
    }

    #[test]
    fn slot_names_roundtrip_and_the_default_writes_no_section() {
        let mut s = Subscriptions::new();
        let (n, sub) = mk("a", "1", &["p"], true, 0);
        s.create(n, sub).unwrap();
        let plain = s.serialize();
        assert_eq!(Subscriptions::deserialize(&plain).unwrap(), s);
        let mut custom = s.clone();
        custom.inner.get_mut("a").unwrap().slot_name = Some("zz".to_string());
        let bytes = custom.serialize();
        assert_eq!(bytes.len(), plain.len() + 7);
        assert_eq!(Subscriptions::deserialize(&bytes).unwrap(), custom);
        custom.inner.get_mut("a").unwrap().slot_name = None;
        assert_eq!(
            Subscriptions::deserialize(&custom.serialize()).unwrap(),
            custom
        );
        let mut made = s.clone();
        made.inner.get_mut("a").unwrap().database = Some("app".to_string());
        assert_eq!(Subscriptions::deserialize(&made.serialize()).unwrap(), made);
    }

    #[test]
    fn table_lists_and_refreshes_roundtrip() {
        let mut s = Subscriptions::new();
        let (n, sub) = mk("a", "1", &["p"], true, 9);
        s.create(n, sub).unwrap();
        let (n, mut sub) = mk("b", "1", &["p"], true, 0);
        sub.sync.ask(true);
        sub.sync.tables = Some(BTreeMap::from([
            ("t".to_string(), 0),
            ("s\0u".to_string(), 77),
        ]));
        s.create(n, sub).unwrap();
        let back = Subscriptions::deserialize(&s.serialize()).unwrap();
        assert_eq!(back, s);
        assert!(
            back.get("b").unwrap().sync.pending() && back.get("a").unwrap().sync.tables.is_none()
        );
        assert!(s.synced("b", BTreeMap::new(), 1) && !s.get("b").unwrap().sync.pending());
    }

    #[test]
    fn empty_roundtrips() {
        let s = Subscriptions::new();
        let bytes = s.serialize();
        assert_eq!(Subscriptions::deserialize(&bytes).unwrap(), s);
    }

    #[test]
    fn single_subscription_roundtrips() {
        let mut s = Subscriptions::new();
        let (n, sub) = mk("sub_a", "20002", &["pub_a"], true, 0);
        s.create(n, sub).unwrap();
        let bytes = s.serialize();
        let s2 = Subscriptions::deserialize(&bytes).unwrap();
        assert_eq!(s2, s);
        assert!(s2.contains("sub_a"));
    }

    #[test]
    fn multi_publication_roundtrips_with_nontrivial_last_pos() {
        let mut s = Subscriptions::new();
        let (n, sub) = mk("sub_z", "20002", &["p1", "p2", "p3"], true, 1_234_567_890);
        s.create(n, sub).unwrap();
        let s2 = Subscriptions::deserialize(&s.serialize()).unwrap();
        assert_eq!(s2, s);
        let r = s2.get("sub_z").unwrap();
        assert_eq!(r.publications, alloc::vec!["p1", "p2", "p3"]);
        assert_eq!(r.last_received_pos, 1_234_567_890);
    }

    #[test]
    fn disabled_roundtrips() {
        let mut s = Subscriptions::new();
        let (n, sub) = mk("sub_off", "20002", &["pub_a"], false, 42);
        s.create(n, sub).unwrap();
        let s2 = Subscriptions::deserialize(&s.serialize()).unwrap();
        assert!(!s2.get("sub_off").unwrap().enabled);
    }

    #[test]
    fn duplicate_name_errors() {
        let mut s = Subscriptions::new();
        let (n1, sub1) = mk("sub_a", "20002", &["pub_a"], true, 0);
        s.create(n1, sub1).unwrap();
        let (n2, sub2) = mk("sub_a", "20003", &["pub_b"], true, 0);
        assert_eq!(
            s.create(n2, sub2).unwrap_err(),
            SubscriptionError::DuplicateName("sub_a".into())
        );
    }

    #[test]
    fn drop_present_and_absent() {
        let mut s = Subscriptions::new();
        let (n, sub) = mk("sub_a", "20002", &["pub_a"], true, 0);
        s.create(n, sub).unwrap();
        assert!(s.drop("sub_a"));
        assert!(!s.drop("sub_a"));
        assert!(!s.drop("never"));
    }

    #[test]
    fn update_last_pos_monotone_and_absent_returns_false() {
        let mut s = Subscriptions::new();
        let (n, sub) = mk("sub_a", "20002", &["pub_a"], true, 100);
        s.create(n, sub).unwrap();
        assert!(s.update_last_received_pos("sub_a", 50)); // ignored (older)
        assert_eq!(s.get("sub_a").unwrap().last_received_pos, 100);
        assert!(s.update_last_received_pos("sub_a", 200));
        assert_eq!(s.get("sub_a").unwrap().last_received_pos, 200);
        assert!(!s.update_last_received_pos("missing", 1));
    }

    #[test]
    fn corrupt_enabled_byte_errors() {
        // Forge a payload with an invalid enabled byte (2).
        let mut buf = Vec::new();
        buf.extend_from_slice(&1u16.to_le_bytes()); // n = 1
        // name
        buf.extend_from_slice(&3u16.to_le_bytes());
        buf.extend_from_slice(b"bad");
        // conn_str
        buf.extend_from_slice(&0u32.to_le_bytes()); // empty
        // pubs (zero)
        buf.extend_from_slice(&0u16.to_le_bytes());
        // bogus enabled
        buf.push(2);
        // last_received_pos
        buf.extend_from_slice(&0u64.to_le_bytes());
        let err = Subscriptions::deserialize(&buf).unwrap_err();
        assert!(matches!(err, SubscriptionError::Corrupt(_)));
    }

    #[test]
    fn deterministic_order_independent_of_insert_sequence() {
        let mut s1 = Subscriptions::new();
        let (n, sub) = mk("z", "20002", &["p1"], true, 0);
        s1.create(n, sub).unwrap();
        let (n, sub) = mk("a", "20003", &["p2"], true, 0);
        s1.create(n, sub).unwrap();
        let mut s2 = Subscriptions::new();
        let (n, sub) = mk("a", "20003", &["p2"], true, 0);
        s2.create(n, sub).unwrap();
        let (n, sub) = mk("z", "20002", &["p1"], true, 0);
        s2.create(n, sub).unwrap();
        assert_eq!(s1.serialize(), s2.serialize());
    }
}
