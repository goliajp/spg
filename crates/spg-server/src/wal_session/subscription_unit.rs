//! A subscriber logs each transaction it applies from a publisher inside
//! one record: the subscription, the publisher LSN it ends at, and the
//! records it applied. A refresh of its tables is one record too
//! (`SUBSCRIPTION_SYNC`): the refresh's number, the tables it left the
//! subscription with, and the copied rows it applied.

use std::collections::BTreeMap;

use spg_engine::Engine;

use super::{ReplayState, WAL_V3_TYPE_SUBSCRIPTION_UNIT, apply_records, bad};
use crate::wal::encode_wal_v3_record;

/// 9.2.0 — `[u16 len][name][u64 refresh done][u64 resume position][u32 n]`
/// n × `[u16 len][table key][u64 copied at]`, then the records applied.
pub(crate) const WAL_V3_TYPE_SUBSCRIPTION_SYNC: u8 = 0x12;

pub(crate) fn encode_subscription_sync(
    name: &str,
    (done, resume): (u64, u64),
    tables: &BTreeMap<String, u64>,
    unit: &[u8],
) -> std::io::Result<Vec<u8>> {
    let short = |s: &str, out: &mut Vec<u8>| -> std::io::Result<()> {
        let len = u16::try_from(s.len()).map_err(|_| std::io::Error::other("name too long"))?;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(s.as_bytes());
        Ok(())
    };
    let mut payload = Vec::new();
    short(name, &mut payload)?;
    payload.extend_from_slice(&done.to_le_bytes());
    payload.extend_from_slice(&resume.to_le_bytes());
    let n = u32::try_from(tables.len()).map_err(|_| std::io::Error::other("too many tables"))?;
    payload.extend_from_slice(&n.to_le_bytes());
    for (key, at) in tables {
        short(key, &mut payload)?;
        payload.extend_from_slice(&at.to_le_bytes());
    }
    payload.extend_from_slice(unit);
    encode_wal_v3_record(WAL_V3_TYPE_SUBSCRIPTION_SYNC, &payload)
}

type Sync<'a> = (&'a str, (u64, u64), BTreeMap<String, u64>, &'a [u8]);

fn decode_subscription_sync(payload: &[u8], frame_off: usize) -> std::io::Result<Sync<'_>> {
    let mut r = super::Reader {
        bytes: payload,
        at: 0,
    };
    let wrong = || bad(frame_off, "subscription_sync");
    let short = |r: &mut super::Reader<'_>| -> Option<String> {
        let len = r.take(2)?;
        let len = usize::from(u16::from_le_bytes([len[0], len[1]]));
        String::from_utf8(r.take(len)?.to_vec()).ok()
    };
    let u64_of = |r: &mut super::Reader<'_>| -> Option<u64> {
        Some(u64::from_le_bytes(r.take(8)?.try_into().ok()?))
    };
    let name_len = short(&mut r).ok_or_else(wrong)?.len();
    let name = core::str::from_utf8(&payload[2..2 + name_len]).map_err(|_| wrong())?;
    let done = u64_of(&mut r).ok_or_else(wrong)?;
    let resume = u64_of(&mut r).ok_or_else(wrong)?;
    let mut tables = BTreeMap::new();
    for _ in 0..r.u32().ok_or_else(wrong)? {
        let key = short(&mut r).ok_or_else(wrong)?;
        tables.insert(key, u64_of(&mut r).ok_or_else(wrong)?);
    }
    Ok((name, (done, resume), tables, &payload[r.at..]))
}

impl ReplayState {
    /// The replay state of subscription `name`'s publisher sessions,
    /// replaying a record whose nested records start `skip` bytes into
    /// its payload at `frame_off`.
    fn subscription(&mut self, name: &str, frame_off: usize, skip: usize) -> &mut ReplayState {
        let origin = self.origin.nested(frame_off, skip);
        let mode = self.mode;
        let sub = self
            .subscriptions
            .entry(name.to_string())
            .or_insert_with(|| ReplayState {
                mode,
                ..ReplayState::follower_boot()
            });
        sub.origin = origin;
        sub
    }

    pub(super) fn replay_unit(
        &mut self,
        payload: &[u8],
        frame_off: usize,
        engine: &mut Engine,
    ) -> std::io::Result<()> {
        let (name, lsn, unit) = decode_subscription_unit(payload, frame_off)?;
        let sub = self.subscription(name, frame_off, payload.len() - unit.len());
        apply_records(unit, engine, sub)?;
        engine.subscription_advance(name, lsn);
        Ok(())
    }

    pub(super) fn replay_sync(
        &mut self,
        payload: &[u8],
        frame_off: usize,
        engine: &mut Engine,
    ) -> std::io::Result<()> {
        let (name, (done, resume), tables, unit) = decode_subscription_sync(payload, frame_off)?;
        let sub = self.subscription(name, frame_off, payload.len() - unit.len());
        apply_records(unit, engine, sub)?;
        engine.subscription_synced(name, tables, done);
        engine.subscription_advance(name, resume);
        Ok(())
    }
}

pub(crate) fn encode_subscription_unit(
    name: &str,
    lsn: u64,
    unit: &[u8],
) -> std::io::Result<Vec<u8>> {
    let len = u16::try_from(name.len())
        .map_err(|_| std::io::Error::other("subscription name too long"))?;
    let mut payload = Vec::with_capacity(2 + name.len() + 8 + unit.len());
    payload.extend_from_slice(&len.to_le_bytes());
    payload.extend_from_slice(name.as_bytes());
    payload.extend_from_slice(&lsn.to_le_bytes());
    payload.extend_from_slice(unit);
    encode_wal_v3_record(WAL_V3_TYPE_SUBSCRIPTION_UNIT, &payload)
}

fn decode_subscription_unit(
    payload: &[u8],
    frame_off: usize,
) -> std::io::Result<(&str, u64, &[u8])> {
    let len = payload
        .get(..2)
        .map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])))
        .ok_or_else(|| bad(frame_off, "subscription_unit"))?;
    let name = payload
        .get(2..2 + len)
        .and_then(|b| core::str::from_utf8(b).ok())
        .ok_or_else(|| bad(frame_off, "subscription_unit"))?;
    let lsn = payload
        .get(2 + len..10 + len)
        .map(|b| u64::from_le_bytes(b.try_into().expect("eight bytes")))
        .ok_or_else(|| bad(frame_off, "subscription_unit"))?;
    Ok((name, lsn, &payload[10 + len..]))
}
