//! `spg revert` and `spg wal-lint`: a server's log applied to an engine,
//! record by record.

use std::fs;

use spg_engine::{Engine, EngineError, QueryResult};

/// Run `sql` as the release that logged it ran it: one before 9.2.0, whose
/// server logs are the ones `decode_one_record` reads.
fn apply(engine: &mut Engine, sql: &str) -> Result<QueryResult, EngineError> {
    engine.replay_as_older_release(true);
    let outcome = spg_engine::replaying_committed(|| engine.execute(sql));
    engine.replay_as_older_release(false);
    outcome
}

pub(crate) fn wal_revert(wal_path: &str, to_seq: u64, out_path: &str) -> Result<u64, String> {
    let mut engine = Engine::new();
    let wal_bytes = fs::read(wal_path).map_err(|e| format!("read wal: {e}"))?;
    let mut applied = 0u64;
    let mut cur = 0usize;
    while cur < wal_bytes.len() && applied < to_seq {
        let (record, total) = decode_one_record(&wal_bytes[cur..])
            .map_err(|e| format!("decode at offset {cur}: {e}"))?;
        cur += total;
        let (sql_bytes, mysql) = match record {
            // Skipped records don't count against the budget (matches
            // `replay_wal_bytes` semantics).
            LintRecord::Skip => continue,
            LintRecord::End => break,
            LintRecord::Sql(sql, mysql) => (sql, mysql),
        };
        let sql = std::str::from_utf8(&sql_bytes)
            .map_err(|e| format!("non-UTF-8 SQL at offset {cur}: {e}"))?;
        engine.set_mysql_dialect(mysql);
        apply(&mut engine, sql)
            .map_err(|e| format!("apply rejected {sql:?} at seq {applied}: {e:?}"))?;
        applied += 1;
    }
    let snapshot = engine.snapshot();
    fs::write(out_path, &snapshot).map_err(|e| format!("write {out_path}: {e}"))?;
    Ok(applied)
}

/// v6.10.5 — dry-run apply every WAL record at `wal_path` to
/// a fresh `Engine` restored from the catalog snapshot at
/// `db_path`. Returns the count of records successfully
/// applied on full success; `(byte_offset, error_msg)` on the
/// first rejection. No persistence — the engine is dropped at
/// fn exit.
pub(crate) fn wal_lint(wal_path: &str, db_path: &str) -> Result<usize, (u64, String)> {
    let snapshot = fs::read(db_path).map_err(|e| (0u64, format!("read schema {db_path}: {e}")))?;
    let mut engine =
        Engine::restore_envelope(&snapshot).map_err(|e| (0u64, format!("restore schema: {e}")))?;
    let wal_bytes = fs::read(wal_path).map_err(|e| (0u64, format!("read wal {wal_path}: {e}")))?;
    // Iterate records via the same v1/v2/v3 dispatch the server
    // boot path uses. We track offsets so a rejection points at
    // the exact byte where the offending record starts.
    let mut applied = 0usize;
    let mut cur = 0usize;
    while cur < wal_bytes.len() {
        let (record, header_plus_payload) = decode_one_record(&wal_bytes[cur..])
            .map_err(|e| (cur as u64, format!("decode: {e}")))?;
        let (sql_bytes, mysql) = match record {
            LintRecord::Skip => {
                cur += header_plus_payload;
                continue;
            }
            LintRecord::End => break,
            LintRecord::Sql(sql, mysql) => (sql, mysql),
        };
        let sql = std::str::from_utf8(&sql_bytes)
            .map_err(|e| (cur as u64, format!("non-UTF-8 SQL: {e}")))?;
        engine.set_mysql_dialect(mysql);
        if let Err(e) = apply(&mut engine, sql) {
            return Err((cur as u64, format!("apply rejected {sql:?}: {e:?}")));
        }
        applied += 1;
        cur += header_plus_payload;
    }
    Ok(applied)
}

/// One WAL record, as `wal-lint` and `revert` read it.
enum LintRecord {
    /// SQL to apply, and whether it was written in the MySQL dialect.
    Sql(Vec<u8>, bool),
    /// Nothing to apply: a durability marker, or the clock and random
    /// readings a statement drew from (9.0.4; the tools replay with their
    /// own).
    Skip,
    /// Where the log ends: the zeros a 9.2.0 server writes ahead of its
    /// records.
    End,
}

/// v6.10.5 — decode one WAL record from a byte tail: the record and its
/// length. Handles the three on-disk formats (v1: 4-byte len; v2:
/// 4-byte `len|0x8000_0000` + 4-byte CRC; v3: 4-byte `len|0xC000_0000`
/// + 4-byte CRC + 1-byte type) just like `replay_wal_bytes`. CRCs are
/// not re-validated here — the caller's intent is "does the SQL string
/// parse + apply against the schema?", not "is the WAL byte stream
/// itself valid?".
///
/// 9.2.0 — a record naming a session (types 0x06–0x0C) is refused: from
/// 9.2.0 on a server's WAL says whose each statement is and in which
/// transaction, and applying the statements in file order on one session
/// is not what the server did (one connection's ROLLBACK would take
/// another's committed row). The server's own replay reads them:
/// `spg-server --replay-only` checks a log, `SPG_REPLAY_UPTO` restores to
/// a point in it. And the clock readings (0x05) and MySQL records (0x04)
/// every 9.0.4+ server writes were refused as unknown types, so neither
/// command read any log a server had written since 9.0.4.
fn decode_one_record(tail: &[u8]) -> Result<(LintRecord, usize), String> {
    if tail.len() < 4 {
        return Err(format!("truncated record: {} < 4 header bytes", tail.len()));
    }
    let raw_len = u32::from_le_bytes(tail[..4].try_into().unwrap());
    if raw_len == 0 {
        return Ok((LintRecord::End, 0));
    }
    const WAL_V2_SENTINEL: u32 = 0x8000_0000;
    const WAL_V3_FLAG: u32 = 0x4000_0000;
    let is_v2 = raw_len & WAL_V2_SENTINEL != 0;
    let is_v3 = is_v2 && (raw_len & WAL_V3_FLAG != 0);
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
    if tail.len() < header_len + rec_len {
        return Err(format!(
            "truncated payload: need {} bytes, got {}",
            header_len + rec_len,
            tail.len()
        ));
    }
    let total = header_len + rec_len;
    let body = &tail[header_len..total];
    if !is_v3 {
        return Ok((LintRecord::Sql(body.to_vec(), false), total));
    }
    // `[algo][bytes]`: 0x00 none, 0x01 LZSS.
    let unpack = |what: &str| -> Result<Vec<u8>, String> {
        let (&algo, rest) = body
            .split_first()
            .ok_or_else(|| format!("v3 {what} record: empty body"))?;
        match algo {
            0x00 => Ok(rest.to_vec()),
            0x01 => {
                spg_crypto::lzss::decompress(rest).map_err(|e| format!("lzss decompress: {e:?}"))
            }
            other => Err(format!("v3 {what} record: unknown algo byte {other:#04x}")),
        }
    };
    let record = match tail[8] {
        0x01 => LintRecord::Sql(body.to_vec(), false),
        0x02 | 0x05 => LintRecord::Skip,
        0x03 => LintRecord::Sql(unpack("compressed")?, false),
        0x04 => LintRecord::Sql(unpack("mysql")?, true),
        0x06..=0x0C => {
            return Err(
                "this WAL names the session of each statement (written by spg-server 9.2.0 \
                 or later); applying it in file order on one session is not what the server \
                 did — check it with `spg-server --replay-only`, restore to a point in it with \
                 SPG_REPLAY_UPTO"
                    .into(),
            );
        }
        other => return Err(format!("v3 unknown type byte {other:#04x}")),
    };
    Ok((record, total))
}
