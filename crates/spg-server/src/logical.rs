//! 9.2.0 — a publisher sends its subscribers whole committed transactions.
//!
//! The publisher forwarded a WAL record when it could name the table the
//! record writes. BEGIN, COMMIT and ROLLBACK name none, so they were
//! filtered out, and the statements between them reached the subscriber
//! as autocommit writes: a transaction the publisher rolled back was
//! applied there anyway (measured: the publisher held `2 3 99`, the
//! subscriber `1 2 3 99`). Session settings were filtered out the same
//! way, so a statement that relied on its session's `search_path` ran in
//! the subscriber's.
//!
//! The decoder here reads the log the way recovery does — by session and
//! transaction (`wal_session`) — and hands on UNITS: an autocommit
//! statement, or a committed transaction whole (its BEGIN, the
//! statements the publication covers, its COMMIT). A transaction that
//! rolls back, or whose session ends or whose server restarts before it
//! commits, sends nothing. Session settings always go (they change no
//! data), and a session's image goes before its first unit on a stream.
//!
//! Where to resume is a COMMIT position: after each record the publisher
//! says every unit that committed up to there has been sent or dropped.
//! On reconnect it decodes the log from its start again — which is what
//! reconstructs the transactions still open at the resume point — and
//! sends only units that commit after it. PostgreSQL's logical decoding
//! behaves this way: changes are sent at commit, in commit order, and a
//! restart skips what the subscriber confirmed.

use std::collections::{BTreeMap, BTreeSet};

use crate::replication::{OwnerKind, PublicationFilter, extract_owner_from_sql};
use crate::wal::RawRecord;
use crate::wal_session::{
    WAL_V3_TYPE_RUN_START, WAL_V3_TYPE_SESSION, WAL_V3_TYPE_SESSION_CLOSE, WAL_V3_TYPE_SESSION_OPEN,
};

/// A session's transaction being collected: the records to send if it
/// commits.
#[derive(Default)]
struct OpenTx {
    records: Vec<u8>,
    /// Whether anything worth sending is in it: a statement the
    /// publication covers, or a session setting (which outlives the
    /// transaction). One that wrote only other tables sends nothing.
    worth_sending: bool,
}

pub(crate) struct LogicalDecoder {
    filter: PublicationFilter,
    /// Units that committed at or before this publisher offset were sent
    /// on an earlier stream.
    confirmed: u64,
    /// The prefix records seen since the last statement, in log order.
    prefix: Vec<u8>,
    /// The session (and whether in its transaction) the next statement
    /// belongs to; `None` for an untagged record.
    session: Option<(u32, bool)>,
    /// Each session's latest image (its `SESSION_OPEN` record).
    images: BTreeMap<u32, Vec<u8>>,
    /// Sessions whose image has gone out on this stream.
    sent_images: BTreeSet<u32>,
    txs: BTreeMap<u32, OpenTx>,
}

impl LogicalDecoder {
    pub(crate) fn new(filter: PublicationFilter, confirmed: u64) -> Self {
        Self {
            filter,
            confirmed,
            prefix: Vec::new(),
            session: None,
            images: BTreeMap::new(),
            sent_images: BTreeSet::new(),
            txs: BTreeMap::new(),
        }
    }

    /// Take the record `raw` (whose bytes end at publisher offset `end`)
    /// and return the unit it completes, if one is to be sent.
    pub(crate) fn feed(
        &mut self,
        rec: &RawRecord<'_>,
        raw: &[u8],
        end: u64,
    ) -> std::io::Result<Option<Vec<u8>>> {
        let statement = match rec.tag {
            None => Some(
                core::str::from_utf8(rec.payload)
                    .map_err(|_| std::io::Error::other("non-UTF-8 SQL in WAL record"))?
                    .to_string(),
            ),
            Some(tag) => crate::wal::statement_of_record(tag, rec.payload, 0)?.map(|(sql, _)| sql),
        };
        let Some(sql) = statement else {
            self.bookkeeping(rec, raw)?;
            return Ok(None);
        };
        let mut unit = core::mem::take(&mut self.prefix);
        unit.extend_from_slice(raw);
        let covered = match extract_owner_from_sql(&sql) {
            OwnerKind::Dml(owner) => self.filter.accepts_owner(&owner),
            OwnerKind::Skip => false,
        };
        let session_setting = is_session_setting(&sql);
        let fresh = end > self.confirmed;
        match self.session.take() {
            Some((s, true)) => {
                let edge = crate::wal_tx_edge(&sql);
                if edge == crate::TxEdge::Opens {
                    self.txs.insert(
                        s,
                        OpenTx {
                            records: unit,
                            worth_sending: false,
                        },
                    );
                    return Ok(None);
                }
                if edge == crate::TxEdge::Closes {
                    let tx = self.txs.remove(&s).unwrap_or_default();
                    if !is_rollback(&sql) && tx.worth_sending && fresh {
                        let mut out = self.image_for(s);
                        out.extend_from_slice(&tx.records);
                        out.extend_from_slice(&unit);
                        return Ok(Some(out));
                    }
                    return Ok(None);
                }
                if covered || session_setting {
                    let tx = self.txs.entry(s).or_default();
                    tx.records.extend_from_slice(&unit);
                    tx.worth_sending = true;
                }
                Ok(None)
            }
            Some((s, false)) => {
                if fresh && (covered || session_setting) {
                    let mut out = self.image_for(s);
                    out.extend_from_slice(&unit);
                    return Ok(Some(out));
                }
                Ok(None)
            }
            None => Ok((fresh && (covered || session_setting)).then_some(unit)),
        }
    }

    /// A record that carries no statement.
    fn bookkeeping(&mut self, rec: &RawRecord<'_>, raw: &[u8]) -> std::io::Result<()> {
        let session_of = |p: &[u8]| -> std::io::Result<u32> {
            let id = p
                .get(..4)
                .ok_or_else(|| std::io::Error::other("short session record"))?;
            Ok(u32::from_le_bytes(id.try_into().expect("four bytes")))
        };
        match rec.tag {
            Some(WAL_V3_TYPE_SESSION_OPEN) => {
                let s = session_of(rec.payload)?;
                self.txs.remove(&s);
                self.sent_images.remove(&s);
                self.images.insert(s, raw.to_vec());
            }
            Some(WAL_V3_TYPE_SESSION) => {
                let s = session_of(rec.payload)?;
                let in_tx = rec.payload.get(4).is_some_and(|b| *b != 0);
                self.session = Some((s, in_tx));
                self.prefix.extend_from_slice(raw);
            }
            Some(WAL_V3_TYPE_SESSION_CLOSE) => {
                let s = session_of(rec.payload)?;
                self.txs.remove(&s);
                self.images.remove(&s);
                self.sent_images.remove(&s);
            }
            Some(WAL_V3_TYPE_RUN_START) => {
                self.txs.clear();
                self.images.clear();
                self.sent_images.clear();
            }
            Some(crate::wal::WAL_V3_TYPE_VOLATILE_INPUTS) => self.prefix.extend_from_slice(raw),
            // Durability markers carry nothing a subscriber applies.
            _ => {}
        }
        Ok(())
    }

    /// The session's image, when it has not gone out on this stream yet.
    fn image_for(&mut self, s: u32) -> Vec<u8> {
        match self.images.get(&s) {
            Some(img) if self.sent_images.insert(s) => img.clone(),
            _ => Vec::new(),
        }
    }
}

/// `SET` / `RESET` — a statement that changes its session and no data.
fn is_session_setting(sql: &str) -> bool {
    let first = sql.split_ascii_whitespace().next().unwrap_or("");
    first.eq_ignore_ascii_case("set") || first.eq_ignore_ascii_case("reset")
}

fn is_rollback(sql: &str) -> bool {
    let first = sql
        .trim_start()
        .split(|c: char| c.is_ascii_whitespace() || c == ';')
        .next()
        .unwrap_or("");
    first.eq_ignore_ascii_case("rollback") || first.eq_ignore_ascii_case("abort")
}
