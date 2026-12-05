//! A subscription catalog's bytes in the snapshot envelope's trailer.

use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::{Subscription, SubscriptionError, Subscriptions, TableSync};

impl Subscriptions {
    /// Format:
    ///   [u16 num_subscriptions]
    ///   for each:
    ///     [u16 name_len][name bytes]
    ///     [u32 conn_str_len][conn_str bytes]
    ///     [u16 num_pubs]
    ///     for each: [u16 p_len][p bytes]
    ///     [u8 enabled]
    ///     [u64 last_received_pos]
    ///   then, only when a slot name is not the subscription's own or a
    ///   subscription is in a database `CREATE DATABASE` made: [u8 1] and for
    ///   each, in order, its slot name and its database, each [u8 0] for
    ///   none or [u8 1][u16 len][bytes]
    ///   then, only when a subscription knows its tables or was asked for a
    ///   refresh: [u8 2] and for each, in order, [u8 0] for no table list or
    ///   [u8 1][u32 n] and n × ([u16 len][key bytes][u64 copied at]), then
    ///   [u64 refreshes asked][u64 refreshes done][u8 copy]
    pub fn serialize(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(2 + self.inner.len() * 64);
        let n = u16::try_from(self.inner.len()).expect("≤ 65,535 subscriptions per cluster");
        out.extend_from_slice(&n.to_le_bytes());
        for (name, sub) in &self.inner {
            write_short_str(&mut out, name);
            write_long_str(&mut out, &sub.conn_str);
            let np = u16::try_from(sub.publications.len())
                .expect("≤ 65,535 publications per subscription");
            out.extend_from_slice(&np.to_le_bytes());
            for p in &sub.publications {
                write_short_str(&mut out, p);
            }
            out.push(u8::from(sub.enabled));
            out.extend_from_slice(&sub.last_received_pos.to_le_bytes());
        }
        let plain = |(n, s): (&String, &Subscription)| {
            s.slot_name.as_ref() == Some(n) && s.database.is_none()
        };
        if !self.inner.iter().all(plain) {
            out.push(1);
            for sub in self.inner.values() {
                write_optional_str(&mut out, sub.slot_name.as_deref());
                write_optional_str(&mut out, sub.database.as_deref());
            }
        }
        if self.inner.values().any(|s| s.sync != TableSync::default()) {
            out.push(2);
            for sub in self.inner.values() {
                write_sync(&mut out, &sub.sync);
            }
        }
        out
    }

    pub fn deserialize(buf: &[u8]) -> Result<Self, SubscriptionError> {
        let mut p = 0usize;
        let n = read_u16(buf, &mut p)? as usize;
        let mut inner = BTreeMap::new();
        for _ in 0..n {
            let name = read_short_str(buf, &mut p)?;
            let conn_str = read_long_str(buf, &mut p)?;
            let np = read_u16(buf, &mut p)? as usize;
            let mut publications = Vec::with_capacity(np);
            for _ in 0..np {
                publications.push(read_short_str(buf, &mut p)?);
            }
            let enabled_byte = read_u8(buf, &mut p)?;
            let enabled = match enabled_byte {
                0 => false,
                1 => true,
                other => {
                    return Err(SubscriptionError::Corrupt(alloc::format!(
                        "invalid `enabled` byte {other}, expected 0 or 1"
                    )));
                }
            };
            let last_received_pos = read_u64(buf, &mut p)?;
            if inner
                .insert(
                    name.clone(),
                    Subscription {
                        conn_str,
                        publications,
                        enabled,
                        last_received_pos,
                        slot_name: Some(name.clone()),
                        database: None,
                        sync: TableSync::default(),
                    },
                )
                .is_some()
            {
                return Err(SubscriptionError::Corrupt(alloc::format!(
                    "duplicate subscription name {name:?} in serialised payload"
                )));
            }
        }
        while p < buf.len() {
            match read_u8(buf, &mut p)? {
                1 => {
                    for sub in inner.values_mut() {
                        sub.slot_name = read_optional_str(buf, &mut p)?;
                        sub.database = read_optional_str(buf, &mut p)?;
                    }
                }
                2 => {
                    for sub in inner.values_mut() {
                        sub.sync = read_sync(buf, &mut p)?;
                    }
                }
                other => {
                    return Err(SubscriptionError::Corrupt(alloc::format!(
                        "unknown subscriptions section {other}"
                    )));
                }
            }
        }
        if p != buf.len() {
            return Err(SubscriptionError::Corrupt(alloc::format!(
                "trailing bytes in subscriptions payload: read {p}, len {}",
                buf.len()
            )));
        }
        Ok(Self { inner })
    }
}

fn write_sync(out: &mut Vec<u8>, sync: &TableSync) {
    match &sync.tables {
        None => out.push(0),
        Some(tables) => {
            out.push(1);
            let n = u32::try_from(tables.len()).expect("≤ 4 billion tables per subscription");
            out.extend_from_slice(&n.to_le_bytes());
            for (key, at) in tables {
                write_short_str(out, key);
                out.extend_from_slice(&at.to_le_bytes());
            }
        }
    }
    out.extend_from_slice(&sync.requested.to_le_bytes());
    out.extend_from_slice(&sync.done.to_le_bytes());
    out.push(u8::from(sync.copy));
}

fn read_sync(buf: &[u8], p: &mut usize) -> Result<TableSync, SubscriptionError> {
    let tables = match read_u8(buf, p)? {
        0 => None,
        _ => {
            let n = read_u32_as_usize(buf, p)?;
            let mut tables = BTreeMap::new();
            for _ in 0..n {
                let key = read_short_str(buf, p)?;
                tables.insert(key, read_u64(buf, p)?);
            }
            Some(tables)
        }
    };
    Ok(TableSync {
        tables,
        requested: read_u64(buf, p)?,
        done: read_u64(buf, p)?,
        copy: read_u8(buf, p)? != 0,
    })
}

fn write_optional_str(out: &mut Vec<u8>, s: Option<&str>) {
    out.push(u8::from(s.is_some()));
    if let Some(s) = s {
        write_short_str(out, s);
    }
}

fn read_optional_str(buf: &[u8], p: &mut usize) -> Result<Option<String>, SubscriptionError> {
    match read_u8(buf, p)? {
        0 => Ok(None),
        _ => read_short_str(buf, p).map(Some),
    }
}

fn write_short_str(out: &mut Vec<u8>, s: &str) {
    let n = u16::try_from(s.len()).expect("subscription / publication name fits in u16");
    out.extend_from_slice(&n.to_le_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn write_long_str(out: &mut Vec<u8>, s: &str) {
    // conn_str may be up to a few hundred bytes; u32 keeps headroom.
    let n = u32::try_from(s.len()).expect("conn_str fits in u32");
    out.extend_from_slice(&n.to_le_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn read_u8(buf: &[u8], p: &mut usize) -> Result<u8, SubscriptionError> {
    let v = buf
        .get(*p)
        .copied()
        .ok_or_else(|| SubscriptionError::Corrupt("short read (u8)".to_string()))?;
    *p += 1;
    Ok(v)
}

fn read_u16(buf: &[u8], p: &mut usize) -> Result<u16, SubscriptionError> {
    let slice = buf
        .get(*p..*p + 2)
        .ok_or_else(|| SubscriptionError::Corrupt("short read (u16)".to_string()))?;
    let arr: [u8; 2] = slice
        .try_into()
        .map_err(|_| SubscriptionError::Corrupt("u16 slice".to_string()))?;
    *p += 2;
    Ok(u16::from_le_bytes(arr))
}

fn read_u32_as_usize(buf: &[u8], p: &mut usize) -> Result<usize, SubscriptionError> {
    let slice = buf
        .get(*p..*p + 4)
        .ok_or_else(|| SubscriptionError::Corrupt("short read (u32)".to_string()))?;
    let arr: [u8; 4] = slice
        .try_into()
        .map_err(|_| SubscriptionError::Corrupt("u32 slice".to_string()))?;
    *p += 4;
    Ok(u32::from_le_bytes(arr) as usize)
}

fn read_u64(buf: &[u8], p: &mut usize) -> Result<u64, SubscriptionError> {
    let slice = buf
        .get(*p..*p + 8)
        .ok_or_else(|| SubscriptionError::Corrupt("short read (u64)".to_string()))?;
    let arr: [u8; 8] = slice
        .try_into()
        .map_err(|_| SubscriptionError::Corrupt("u64 slice".to_string()))?;
    *p += 8;
    Ok(u64::from_le_bytes(arr))
}

fn read_short_str(buf: &[u8], p: &mut usize) -> Result<String, SubscriptionError> {
    let n = read_u16(buf, p)? as usize;
    let slice = buf.get(*p..*p + n).ok_or_else(|| {
        SubscriptionError::Corrupt(alloc::format!("short read (short str, {n} bytes)"))
    })?;
    *p += n;
    core::str::from_utf8(slice)
        .map(ToString::to_string)
        .map_err(|e| SubscriptionError::Corrupt(alloc::format!("non-UTF-8 str: {e}")))
}

fn read_long_str(buf: &[u8], p: &mut usize) -> Result<String, SubscriptionError> {
    let n = read_u32_as_usize(buf, p)?;
    let slice = buf.get(*p..*p + n).ok_or_else(|| {
        SubscriptionError::Corrupt(alloc::format!("short read (long str, {n} bytes)"))
    })?;
    *p += n;
    core::str::from_utf8(slice)
        .map(ToString::to_string)
        .map_err(|e| SubscriptionError::Corrupt(alloc::format!("non-UTF-8 conn_str: {e}")))
}
