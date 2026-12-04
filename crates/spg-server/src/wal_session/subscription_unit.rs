//! A subscriber logs each transaction it applies from a publisher inside
//! one record: the subscription, the publisher LSN it ends at, and the
//! records it applied.

use super::{WAL_V3_TYPE_SUBSCRIPTION_UNIT, bad};
use crate::wal::encode_wal_v3_record;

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

pub(super) fn decode_subscription_unit(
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
