//! Reading a WAL chunk record by record, and where that stops: its end,
//! a torn tail, or damage with intact records after it.

use crate::wal_parse::{
    Damage, legacy_record_ok, parse_v6_record_body, reopened_after, torn_or_corrupt,
};
use crate::{
    WAL_V2_SENTINEL, WAL_V3_FLAG, WAL_V3_TYPE_AUTO_COMMIT_SQL, WAL_V3_TYPE_DURABILITY_CHECKPOINT,
    WAL_V4_EXTRA_HEADER, WAL_V4_NO_CLOCK, WAL_V4_TYPE_AUTO_COMMIT_SQL,
    WAL_V4_TYPE_CHECKPOINT_MARKER, WAL_V4_TYPE_TX_COMMIT_SQL, WAL_V5_TYPE_ROW_REDO, WAL_V6_FLAG,
    WalRecord, wal_synced,
};

/// What [`scan`] read.
pub(crate) struct Scan<'a> {
    pub(crate) records: Vec<WalRecord<'a>>,
    /// Where reading stopped: the end of the last intact record.
    pub(crate) end: usize,
    /// Set when reading stopped at damage rather than a torn tail.
    pub(crate) damage: Option<Damage>,
}

/// [`crate::parse_wal_records`], plus the length of the intact prefix.
pub(crate) fn parse_wal_prefix(wal_bytes: &[u8]) -> Result<(Vec<WalRecord<'_>>, usize), String> {
    let s = scan(wal_bytes, 0)?;
    match s.damage {
        Some(d) => Err(d.msg),
        None => Ok((s.records, s.end)),
    }
}

/// Read the records of a chunk from `start` to its end, a torn tail, or
/// damage. `Err` only for what this release cannot read at all, such as
/// a record type a newer release wrote.
pub(crate) fn scan(wal_bytes: &[u8], start: usize) -> Result<Scan<'_>, String> {
    let mut out = Vec::new();
    let mut cur = start;
    let mut damage = None;
    // a synced mark seen: this release writes the rest of the chunk
    let mut marked = false;
    while cur < wal_bytes.len() {
        if wal_bytes.len() - cur < 4 {
            break;
        }
        let raw_len = u32::from_le_bytes(wal_bytes[cur..cur + 4].try_into().unwrap());
        let is_v2 = raw_len & WAL_V2_SENTINEL != 0;
        let is_v3 = is_v2 && (raw_len & WAL_V3_FLAG != 0);
        let is_v6 = is_v3 && (raw_len & WAL_V6_FLAG != 0);
        // zeroed bytes pass as empty v1 records; nothing since v2 is
        // written without a checksum
        if marked && !is_v2 {
            damage =
                torn_or_corrupt(wal_bytes, cur, "a v1 record after a synced mark", marked).err();
            break;
        }
        // with no mark, zeros are where an earlier release's last batch
        // never reached the disk, and what follows them was never
        // acknowledged; unless that release reopened over them, read
        // them as empty records and checkpointed past them
        if !marked && raw_len == 0 {
            if !reopened_after(wal_bytes, cur) {
                break;
            }
            while wal_bytes.len() - cur >= 4 && wal_bytes[cur..cur + 4] == [0; 4] {
                cur += 4;
            }
            continue;
        }
        // v7.37.13 (A1.2) — v6 envelope: parser dispatches on
        // V6_FLAG before falling through to the v3/v4/v5 paths.
        if is_v6 {
            let len_mask = !(WAL_V2_SENTINEL | WAL_V3_FLAG | WAL_V6_FLAG);
            let rec_len = (raw_len & len_mask) as usize;
            match parse_v6_record_body(wal_bytes, cur, rec_len) {
                Err(e) => {
                    damage = torn_or_corrupt(wal_bytes, cur, &e, marked).err();
                    break;
                }
                Ok((view, total)) if view.type_byte == wal_synced::SYNCED => {
                    marked = true;
                    cur += total;
                    continue;
                }
                Ok((view, total)) => {
                    out.push(WalRecord {
                        offset: cur,
                        type_byte: view.type_byte,
                        commit_lsn: Some(view.commit_lsn),
                        commit_unix_us: if view.commit_unix_us == WAL_V4_NO_CLOCK {
                            None
                        } else {
                            Some(view.commit_unix_us)
                        },
                        prev_lsn: Some(view.prev_lsn),
                        sql: view.payload,
                    });
                    cur += total;
                    continue;
                }
            }
        }
        let len_mask = if is_v3 {
            !(WAL_V2_SENTINEL | WAL_V3_FLAG)
        } else {
            !WAL_V2_SENTINEL
        };
        let rec_len = (raw_len & len_mask) as usize;
        let header_len = if is_v3 {
            9
        } else if is_v2 {
            8
        } else {
            4
        };
        match legacy_record_ok(wal_bytes, cur, marked) {
            Ok(true) => {}
            Ok(false) => break,
            Err(d) => {
                damage = Some(d);
                break;
            }
        }
        if !is_v3 {
            // v1 / v2 records carry no type byte; treat as legacy
            // auto-commit SQL with no LSN/time.
            let sql = &wal_bytes[cur + header_len..cur + header_len + rec_len];
            out.push(WalRecord {
                offset: cur,
                type_byte: WAL_V3_TYPE_AUTO_COMMIT_SQL,
                commit_lsn: None,
                commit_unix_us: None,
                prev_lsn: None,
                sql,
            });
            cur += header_len + rec_len;
            continue;
        }
        let type_byte = wal_bytes[cur + 8];
        match type_byte {
            WAL_V3_TYPE_AUTO_COMMIT_SQL => {
                let sql = &wal_bytes[cur + header_len..cur + header_len + rec_len];
                out.push(WalRecord {
                    offset: cur,
                    type_byte,
                    commit_lsn: None,
                    commit_unix_us: None,
                    prev_lsn: None,
                    sql,
                });
                cur += header_len + rec_len;
            }
            WAL_V3_TYPE_DURABILITY_CHECKPOINT => {
                out.push(WalRecord {
                    offset: cur,
                    type_byte,
                    commit_lsn: None,
                    commit_unix_us: None,
                    prev_lsn: None,
                    sql: &[],
                });
                cur += header_len + rec_len;
            }
            WAL_V4_TYPE_CHECKPOINT_MARKER => {
                out.push(checkpoint_marker(wal_bytes, cur, header_len, rec_len)?);
                cur += header_len + rec_len;
            }
            WAL_V4_TYPE_AUTO_COMMIT_SQL | WAL_V4_TYPE_TX_COMMIT_SQL | WAL_V5_TYPE_ROW_REDO => {
                let v4_total = header_len + WAL_V4_EXTRA_HEADER + rec_len;
                if wal_bytes.len() - cur < v4_total {
                    break;
                }
                let lsn = u64::from_le_bytes(
                    wal_bytes[cur + header_len..cur + header_len + 8]
                        .try_into()
                        .unwrap(),
                );
                let ts_raw = i64::from_le_bytes(
                    wal_bytes[cur + header_len + 8..cur + header_len + 16]
                        .try_into()
                        .unwrap(),
                );
                let commit_unix_us = if ts_raw == WAL_V4_NO_CLOCK {
                    None
                } else {
                    Some(ts_raw)
                };
                let sql_start = cur + header_len + WAL_V4_EXTRA_HEADER;
                let sql = &wal_bytes[sql_start..sql_start + rec_len];
                out.push(WalRecord {
                    offset: cur,
                    type_byte,
                    commit_lsn: Some(lsn),
                    commit_unix_us,
                    prev_lsn: None,
                    sql,
                });
                cur += v4_total;
            }
            other => {
                return Err(format!(
                    "WAL parse: unknown type byte {other:#04x} at offset {cur}"
                ));
            }
        }
    }
    Ok(Scan {
        records: out,
        end: cur,
        damage,
    })
}

/// The checkpoint marker at `cur`, its checksum already verified.
fn checkpoint_marker(
    wal_bytes: &[u8],
    cur: usize,
    header_len: usize,
    rec_len: usize,
) -> Result<WalRecord<'_>, String> {
    // v7.18 PITR — payload = (lsn u64)(ts i64)(path_len u16)(path bytes).
    // We surface lsn + ts on the WalRecord; the path lives
    // in `sql` since the type byte already disambiguates
    // record meaning and adding a dedicated field would
    // bloat the iterator return type for every variant.
    if rec_len < 18 {
        return Err(format!(
            "WAL parse: checkpoint marker at offset {cur} too short ({rec_len} bytes)"
        ));
    }
    let lsn = u64::from_le_bytes(
        wal_bytes[cur + header_len..cur + header_len + 8]
            .try_into()
            .unwrap(),
    );
    let ts_raw = i64::from_le_bytes(
        wal_bytes[cur + header_len + 8..cur + header_len + 16]
            .try_into()
            .unwrap(),
    );
    let path_len = u16::from_le_bytes(
        wal_bytes[cur + header_len + 16..cur + header_len + 18]
            .try_into()
            .unwrap(),
    ) as usize;
    if rec_len < 18 + path_len {
        return Err(format!(
            "WAL parse: checkpoint marker at offset {cur} truncated path"
        ));
    }
    let path_start = cur + header_len + 18;
    let path_bytes = &wal_bytes[path_start..path_start + path_len];
    let commit_unix_us = if ts_raw == WAL_V4_NO_CLOCK {
        None
    } else {
        Some(ts_raw)
    };
    Ok(WalRecord {
        offset: cur,
        type_byte: WAL_V4_TYPE_CHECKPOINT_MARKER,
        commit_lsn: Some(lsn),
        commit_unix_us,
        prev_lsn: None,
        sql: path_bytes,
    })
}
