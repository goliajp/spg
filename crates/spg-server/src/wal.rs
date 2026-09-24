//! WAL v2/v3 record codec, the leader-batched commit queue, and WAL
//! replay. Lifted out of `main.rs` (server file split). Re-exported at
//! the crate root via `pub(crate) use wal::*` so `crate::append_wal`,
//! `crate::WAL_V2_SENTINEL`, etc. keep resolving for flusher / replication.

use std::env;
use std::io::Write;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use spg_engine::{Engine, QueryResult};

use crate::{
    CommitResult, CommitTask, DEFAULT_COMMIT_GROUP_MAX, ServerState, parse_env_u64, parse_env_usize,
};
use crate::{observability, pubsub};

/// WAL record format (sentinel-bit framing across versions):
///   v1 (≤ v4.36): `[u32 LE len][len bytes]`                                bit 31 = 0
///   v2 (v4.37+):  `[u32 LE (len | 0x8000_0000)][u32 LE crc32][len bytes]`  bit 31 = 1, bit 30 = 0
///   v3 (v4.41+):  `[u32 LE (len | 0xC000_0000)][u32 LE crc32][1 byte type][len bytes payload]`
///                                                                          bit 31 = 1, bit 30 = 1
///
/// v1 lengths are << 2 GiB in practice so bit 31 was free for the
/// v2 sentinel; v2 lengths are << 1 GiB in practice so bit 30 was
/// free for v3. `len` in the v3 frame counts only the `payload`
/// body (the leading type byte is fixed header overhead, kept out
/// of `len` so the quota math stays simple).
///
/// The CRC32 in v3 covers `[type byte || payload]` — the type byte
/// is integrity-protected too. Unknown type bytes during replay
/// return a hard error (no silent skip).
///
/// Old v4.x binaries reading v3 records crash on the "huge len" —
/// forward-compat isn't required by STABILITY (clients only need
/// to read older formats).
pub(crate) const WAL_V2_SENTINEL: u32 = 0x8000_0000;
pub(crate) const WAL_V3_FLAG: u32 = 0x4000_0000;
pub(crate) const WAL_V3_SENTINEL: u32 = WAL_V2_SENTINEL | WAL_V3_FLAG;

/// v5.4.2 — cached `SPG_SYNCHRONOUS_COMMIT` parse. Returns `true`
/// when async-commit mode is opted in (`SPG_SYNCHRONOUS_COMMIT` ∈
/// {`off`, `false`, `0`}, case-insensitive). The result is cached
/// behind `OnceLock` because the env is read once per process; a
/// benchmark that flips the knob must restart the server.
///
/// In async mode the WAL write path skips `sync_data` — the
/// flusher thread (v5.4.1) handles durability via periodic
/// `durability_checkpoint` markers. The opt-in keyword set is
/// the same one `FlusherConfig::from_env` recognises, so a
/// misread env stays consistent across both modules.
pub(crate) fn synchronous_commit_disabled() -> bool {
    static CACHED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CACHED.get_or_init(|| {
        std::env::var("SPG_SYNCHRONOUS_COMMIT")
            .is_ok_and(|s| matches!(s.trim().to_lowercase().as_str(), "off" | "false" | "0"))
    })
}

/// v4.41 v3 record type tags. Reserve a byte rather than a bit so
/// future record kinds (binary INSERT, multi-row batch, snapshot
/// marker) can all share the v3 frame without another sentinel.
pub(crate) const WAL_V3_TYPE_AUTO_COMMIT_SQL: u8 = 0x01;
/// v5.4.0 — durability checkpoint marker. Payload is `[u64 LE
/// byte_offset]`, the WAL byte position where this marker frame
/// starts (i.e. how many bytes of WAL preceded it). Semantics:
/// "every WAL byte before this marker had successfully reached
/// `fsync` at the time the marker was written." The flusher
/// thread in async-commit mode (v5.4.1+) emits one every N
/// records or N microseconds. Replay treats this as a no-op
/// (engine state isn't mutated); the marker is purely metadata
/// for crash-recovery debugging and chaos tests that need to
/// know how much of an async-commit window was durable on kill.
pub(crate) const WAL_V3_TYPE_DURABILITY_CHECKPOINT: u8 = 0x02;

/// v6.6.1 — LZSS-compressed auto-commit SQL. Payload layout:
///   `[u8 algo][compressed bytes]`
/// where `algo = 0x01` reserves room for v6.x to add LZ4 / zstd
/// without another type-tag bump. The compressed bytes are
/// `spg_crypto::lzss::compress(sql.as_bytes())`. Replay decompresses
/// and routes through `Engine::execute` exactly like type 0x01.
pub(crate) const WAL_V3_TYPE_COMPRESSED_SQL: u8 = 0x03;
/// v7.39.2 — an auto-commit statement executed in the MySQL DIALECT.
///
/// Recovery replays the SQL TEXT, and the recovering engine speaks
/// PostgreSQL, so every MySQL-only marker a column carries was parsed
/// away: measured on 7.39.1, `TINYINT` came back `smallint`, `MEDIUMINT`
/// came back `int`, a declared `TIMESTAMP` came back `datetime`, and
/// `DATETIME(3)` lost its fractional-seconds precision and started
/// storing microseconds. A `mysqldump` taken after a bounce wrote a
/// DIFFERENT schema from the one that was created, and nothing said so.
///
/// The payload is `[u8 algo][bytes]` — algo `0x00` raw, `0x01` LZSS —
/// so one tag covers both the compressed and uncompressed cases. A
/// PostgreSQL session still writes 0x01 / 0x03 exactly as before, so a
/// WAL from a PG-only deployment is byte-identical to 7.39.1's.
pub(crate) const WAL_V3_TYPE_MYSQL_SQL: u8 = 0x04;
/// 9.0.4 — the clock reading and the PRNG state the NEXT SQL record's
/// statement ran under. Payload `[i64 LE micros][u64 LE random state]`.
///
/// The WAL records SQL TEXT, so recovery runs the statement again, and
/// a value the statement derived from the clock or the PRNG was
/// derived afresh. Measured on the published 9.0.3 against PostgreSQL
/// 18.6: a `DEFAULT now()` column came back holding the moment of
/// recovery, moving again on the next restart and settling only once a
/// CHECKPOINT had written the row out — so a stopped-and-copied data
/// directory held different data from the one it was copied from.
///
/// Written as its OWN record, immediately before the SQL record it
/// belongs to and in the same group, so the plain / compressed /
/// MySQL SQL tags are unchanged and a WAL without these records — one
/// an older build wrote — replays exactly as it did before.
pub(crate) const WAL_V3_TYPE_VOLATILE_INPUTS: u8 = 0x05;
/// The `algo` byte for an uncompressed `WAL_V3_TYPE_MYSQL_SQL` payload.
pub(crate) const WAL_COMPRESS_ALGO_NONE: u8 = 0x00;
pub(crate) const WAL_COMPRESS_ALGO_LZSS: u8 = 0x01;
/// Compression threshold (bytes). SQL payloads smaller than this
/// skip the encoder — LZSS overhead doesn't pay off below ~256 B.
/// Operator-tunable via `SPG_COMPRESSION_MIN_BYTES` env (v6.6.3).
pub(crate) const WAL_COMPRESS_MIN_BYTES: usize = 256;

/// 9.0.4 — the record that precedes a statement's own, carrying what
/// the statement drew from. `None` (no statement running, or no clock
/// installed) writes nothing: the SQL record then replays as it always
/// did.
pub(crate) fn encode_wal_volatile_inputs(volatiles: Option<(i64, u64)>) -> Vec<u8> {
    let Some((micros, random)) = volatiles else {
        return Vec::new();
    };
    let mut payload = [0u8; 16];
    payload[..8].copy_from_slice(&micros.to_le_bytes());
    payload[8..].copy_from_slice(&random.to_le_bytes());
    // 16 bytes cannot alias the framing sentinels, so this cannot fail.
    encode_wal_v3_record(WAL_V3_TYPE_VOLATILE_INPUTS, &payload)
        .expect("a 16-byte payload is always encodable")
}

pub(crate) fn encode_wal_record(sql: &str) -> std::io::Result<Vec<u8>> {
    let len = u32::try_from(sql.len())
        .map_err(|_| std::io::Error::other("SQL too large for WAL entry"))?;
    if len & WAL_V2_SENTINEL != 0 {
        return Err(std::io::Error::other(
            "SQL byte count would alias the v4.37 WAL framing sentinel (≥ 2 GiB)",
        ));
    }
    let crc = spg_crypto::crc32::crc32(sql.as_bytes());
    let mut entry = Vec::with_capacity(8 + sql.len());
    entry.extend_from_slice(&(len | WAL_V2_SENTINEL).to_le_bytes());
    entry.extend_from_slice(&crc.to_le_bytes());
    entry.extend_from_slice(sql.as_bytes());
    Ok(entry)
}

/// v4.41 v3 encoder. `payload` is the body bytes (semantics
/// depend on `type_tag`); the returned slice is the framed record
/// `[sentinel|len][crc32(type||payload)][type][payload]`. The CRC
/// covers `type` so a corrupted type byte fails the replay check.
pub(crate) fn encode_wal_v3_record(type_tag: u8, payload: &[u8]) -> std::io::Result<Vec<u8>> {
    let len = u32::try_from(payload.len())
        .map_err(|_| std::io::Error::other("WAL v3 payload too large"))?;
    // bit 30 + bit 31 are reserved; payload < 1 GiB in practice
    // covers any auto-commit SQL or per-INSERT binary batch we ship.
    if len & (WAL_V2_SENTINEL | WAL_V3_FLAG) != 0 {
        return Err(std::io::Error::other(
            "WAL v3 payload size would alias the v4.41 sentinel bits (≥ 1 GiB)",
        ));
    }
    let mut crc_input = Vec::with_capacity(1 + payload.len());
    crc_input.push(type_tag);
    crc_input.extend_from_slice(payload);
    let crc = spg_crypto::crc32::crc32(&crc_input);
    let mut entry = Vec::with_capacity(9 + payload.len());
    entry.extend_from_slice(&(len | WAL_V3_SENTINEL).to_le_bytes());
    entry.extend_from_slice(&crc.to_le_bytes());
    entry.push(type_tag);
    entry.extend_from_slice(payload);
    Ok(entry)
}

/// v6.6.1 — encode an auto-commit SQL record, applying LZSS
/// compression when the payload would benefit. Falls back to the
/// uncompressed v3 type=0x01 path when:
///   - SPG_WAL_COMPRESSION env is `none`
///   - SQL bytes < SPG_COMPRESSION_MIN_BYTES env (default 256)
///   - LZSS output isn't actually smaller than input (pathological)
/// Returns the framed record bytes ready for WAL append.
///
/// v6.6.3 — increments `Metrics.wal_bytes_uncompressed_in` and
/// `wal_bytes_compressed_out` so the `/metrics` endpoint can
/// derive the live ratio.
/// v7.39.2 — `mysql` says the statement ran in the MySQL dialect, so
/// recovery can parse it the same way it was parsed the first time.
pub(crate) fn encode_wal_auto_commit_sql_mysql(
    sql: &str,
    metrics: &observability::Metrics,
) -> std::io::Result<Vec<u8>> {
    use std::sync::atomic::Ordering;
    metrics
        .wal_bytes_uncompressed_in
        .fetch_add(sql.len() as u64, Ordering::Relaxed);
    let threshold = wal_compression_min_bytes();
    let payload = if !wal_compression_enabled() || sql.len() < threshold {
        let mut p = Vec::with_capacity(1 + sql.len());
        p.push(WAL_COMPRESS_ALGO_NONE);
        p.extend_from_slice(sql.as_bytes());
        p
    } else {
        let compressed = spg_crypto::lzss::compress(sql.as_bytes());
        if compressed.len() + 1 >= sql.len() {
            let mut p = Vec::with_capacity(1 + sql.len());
            p.push(WAL_COMPRESS_ALGO_NONE);
            p.extend_from_slice(sql.as_bytes());
            p
        } else {
            let mut p = Vec::with_capacity(1 + compressed.len());
            p.push(WAL_COMPRESS_ALGO_LZSS);
            p.extend_from_slice(&compressed);
            p
        }
    };
    let out = encode_wal_v3_record(WAL_V3_TYPE_MYSQL_SQL, &payload)?;
    metrics
        .wal_bytes_compressed_out
        .fetch_add(out.len() as u64, Ordering::Relaxed);
    Ok(out)
}

pub(crate) fn encode_wal_auto_commit_sql_metrics(
    sql: &str,
    metrics: &observability::Metrics,
) -> std::io::Result<Vec<u8>> {
    use std::sync::atomic::Ordering;
    let raw_len = sql.len() as u64;
    metrics
        .wal_bytes_uncompressed_in
        .fetch_add(raw_len, Ordering::Relaxed);
    let threshold = wal_compression_min_bytes();
    if !wal_compression_enabled() || sql.len() < threshold {
        let out = encode_wal_v3_record(WAL_V3_TYPE_AUTO_COMMIT_SQL, sql.as_bytes())?;
        metrics
            .wal_bytes_compressed_out
            .fetch_add(out.len() as u64, Ordering::Relaxed);
        return Ok(out);
    }
    let compressed = spg_crypto::lzss::compress(sql.as_bytes());
    // Compressed payload = [algo byte][compressed bytes]. Compare
    // against the uncompressed SQL length to decide.
    if compressed.len() + 1 >= sql.len() {
        let out = encode_wal_v3_record(WAL_V3_TYPE_AUTO_COMMIT_SQL, sql.as_bytes())?;
        metrics
            .wal_bytes_compressed_out
            .fetch_add(out.len() as u64, Ordering::Relaxed);
        return Ok(out);
    }
    let mut payload = Vec::with_capacity(1 + compressed.len());
    payload.push(WAL_COMPRESS_ALGO_LZSS);
    payload.extend_from_slice(&compressed);
    let out = encode_wal_v3_record(WAL_V3_TYPE_COMPRESSED_SQL, &payload)?;
    metrics
        .wal_bytes_compressed_out
        .fetch_add(out.len() as u64, Ordering::Relaxed);
    Ok(out)
}

/// v6.6.1 — encode without metrics. Used in test paths and the
/// few callers that don't have ServerState handy. Production
/// commit_queue path uses `_metrics`.
#[allow(dead_code)]
pub(crate) fn encode_wal_auto_commit_sql(sql: &str) -> std::io::Result<Vec<u8>> {
    let threshold = wal_compression_min_bytes();
    if !wal_compression_enabled() || sql.len() < threshold {
        return encode_wal_v3_record(WAL_V3_TYPE_AUTO_COMMIT_SQL, sql.as_bytes());
    }
    let compressed = spg_crypto::lzss::compress(sql.as_bytes());
    if compressed.len() + 1 >= sql.len() {
        return encode_wal_v3_record(WAL_V3_TYPE_AUTO_COMMIT_SQL, sql.as_bytes());
    }
    let mut payload = Vec::with_capacity(1 + compressed.len());
    payload.push(WAL_COMPRESS_ALGO_LZSS);
    payload.extend_from_slice(&compressed);
    encode_wal_v3_record(WAL_V3_TYPE_COMPRESSED_SQL, &payload)
}

/// v6.6.3 — operator-tunable threshold (bytes). SQL payloads
/// smaller than this skip LZSS. Default 256; env-tunable via
/// `SPG_COMPRESSION_MIN_BYTES`. Cached after first call.
pub(crate) fn wal_compression_min_bytes() -> usize {
    static CHECKED: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *CHECKED.get_or_init(|| {
        std::env::var("SPG_COMPRESSION_MIN_BYTES")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(WAL_COMPRESS_MIN_BYTES)
    })
}

/// v6.6.1 — runtime check of `SPG_WAL_COMPRESSION` env. Default
/// `lzss` (enabled). `none` disables. Cached after first call.
/// v7.39 (round 194) — WAL compression is now OPT-IN
/// (`SPG_WAL_COMPRESSION=lzss`), default off. The v6.6.1 default-on
/// put the LZSS encoder on the commit critical path INSIDE the engine
/// write lock: compressing a 24 KB multi-row VALUES statement costs
/// ~12 ms (~2 MB/s), 6× the write itself — the r194 wire panel showed
/// insert_batch_1k at 14.6 ms vs 2.3 ms with compression off, for a
/// saving of ~14 KB whose write cost is microseconds. Disk-constrained
/// operators can still opt in; an LZSS throughput attack is the
/// recorded follow-up that could earn the default back.
pub(crate) fn wal_compression_enabled() -> bool {
    static CHECKED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CHECKED.get_or_init(|| {
        std::env::var("SPG_WAL_COMPRESSION")
            .is_ok_and(|v| v.eq_ignore_ascii_case("lzss") || v.eq_ignore_ascii_case("on"))
    })
}

/// v4.41 single-record byte total for the v3 auto-commit wrap.
/// 9 bytes of header (4 sentinel+len + 4 CRC + 1 type) plus the
/// SQL payload. Replaces the v4.34 three-v2-record block
/// (`8+5 BEGIN + 8+sql + 8+6 COMMIT` = 35 + sql bytes) with
/// 9 + sql bytes — same quota check, smaller footprint.
pub(crate) fn wal_v3_auto_commit_size(sql: &str) -> u64 {
    9u64 + sql.len() as u64
}

/// v5.4.0 — encode a `durability_checkpoint` v3 record. Payload
/// is the 8-byte LE WAL byte offset where this marker frame
/// starts (i.e. the WAL file length *before* this marker is
/// appended). The framed wrap is the standard v3 envelope:
///
///   `[u32 (len=8 | 0xC000_0000)] [u32 crc32(type || payload)] [type=0x02] [u64 LE byte_offset]`
///
/// Total frame size = 17 bytes. CRC covers `[type || payload]`,
/// matching every other v3 frame.
pub(crate) fn encode_durability_marker(byte_offset: u64) -> std::io::Result<Vec<u8>> {
    encode_wal_v3_record(
        WAL_V3_TYPE_DURABILITY_CHECKPOINT,
        &byte_offset.to_le_bytes(),
    )
}

/// v5.4.0 — append one `durability_checkpoint` marker to the WAL
/// and `sync_data` so the marker plus every byte preceding it is
/// confirmed durable. Returns the WAL byte offset where the marker
/// frame started (= recorded `byte_offset` payload), so callers
/// (the flusher thread in v5.4.1+) can update durability-lag
/// metrics by diffing against the WAL's current end-of-file.
///
/// Shares the same quota / `wal_min_free_bytes` water-mark check
/// the auto-commit write path (`append_wal_v3_group`) runs — a
/// marker that violates the disk-full chaos contract fails the
/// same way an INSERT would, so the flusher thread can degrade
/// gracefully. No-WAL servers return `Ok(0)` (nothing to mark).
///
/// v5.4.4 — lock-free fsync. The marker bytes are written under
/// the `wal` mutex (microseconds), then the mutex is released
/// **before** `sync_data` is called via `wal_sync_clone` (a
/// `try_clone`'d handle to the same underlying file). The OS sees
/// both descriptors as the same file; `sync_data` works on the
/// file's data without needing exclusive access. This decouples
/// the flusher's fsync latency (~5 ms on macOS APFS) from the
/// client write path, restoring the v5.4.2 async-commit throughput
/// promise — without this fix the flusher mutex monopolises the
/// WAL and client INSERTs back up behind fsync (real bug observed
/// in the v5.4.4 smoke test: async mode 9× SLOWER than sync).
pub(crate) fn append_durability_marker(state: &ServerState) -> std::io::Result<u64> {
    let Some(wal_mutex) = state.wal.as_ref() else {
        return Ok(0);
    };
    let pre_marker_offset = {
        let mut wal = wal_mutex
            .lock()
            .map_err(|_| std::io::Error::other("wal mutex poisoned"))?;
        let pre_marker_offset = wal.metadata()?.len();
        let entry = encode_durability_marker(pre_marker_offset)?;
        if let Some(quota) = state.chaos.wal_quota_bytes
            && pre_marker_offset.saturating_add(entry.len() as u64) > quota
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::StorageFull,
                format!(
                    "wal quota exceeded by durability marker: cur={pre_marker_offset} + {} > quota={quota}",
                    entry.len()
                ),
            ));
        }
        if let Some(min_free) = state.limits.wal_min_free_bytes
            && let Some(wal_path) = state.wal_path.as_deref()
        {
            let free = wal_volume_free_bytes(wal_path)?;
            if free < min_free {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::StorageFull,
                    format!(
                        "WAL volume below water-mark for durability marker: free={free} < SPG_WAL_MIN_FREE_BYTES={min_free}"
                    ),
                ));
            }
        }
        // 9.0.4 — see `append_wal_v3_group`: a partial write leaves a
        // half-record the next append hides behind, and recovery then
        // refuses to run.
        let pre_marker_len = wal.metadata()?.len();
        if let Err(e) = wal.write_all(&entry) {
            let _ = wal.set_len(pre_marker_len);
            return Err(e);
        }
        tee(&entry);
        wal.lsn_at(pre_marker_offset)
        // wal mutex guard dropped here
    };
    // Fsync without holding the wal mutex. Both `wal_sync_clone`
    // and `wal` reference the same kernel file; `sync_data` only
    // needs `&File`. Client INSERTs can re-acquire the mutex
    // freely during the fsync.
    WAL_FSYNCS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let sync_handle = state
        .wal_sync_clone
        .read()
        .map_err(|_| std::io::Error::other("wal sync handle poisoned"))?
        .clone();
    if let Some(sync_handle) = sync_handle {
        wal_sync(&sync_handle)?;
    } else {
        // Fallback: `try_clone` failed at startup (very rare). Take
        // the mutex briefly to sync — the slow case, but at least
        // correct.
        let wal = wal_mutex
            .lock()
            .map_err(|_| std::io::Error::other("wal mutex poisoned"))?;
        wal_sync(&wal)?;
    }
    Ok(pre_marker_offset)
}

/// v4.42 — concatenate already-framed v3 records for a group of
/// auto-commit writes and append them in **one** `write_all` +
/// **one** `sync_data`. The leader calls this between the prepare
/// and install phases of `run_leader_commit_round` so all writers
/// in the group share a single fsync. `entries` is the framed
/// payload sequence (each item is what `encode_wal_v3_record`
/// produced for one task's SQL). Quota / disk-water-mark checks
/// happen once for the whole batch, so a leader either commits
/// the whole group or rolls back every member — same fan-out
/// invariant `chaos_disk_full_multi_client_group_rollback_all_writers`
/// pins.
/// v7.37.15 (r172) — effective `synchronous_commit` for the current
/// session. PG semantics: the session GUC (set via SQL
/// `SET synchronous_commit = off`) decides whether this commit waits
/// for fsync; `SPG_SYNCHRONOUS_COMMIT` stays the process default when
/// no session value is set. The engine's session_params store is
/// process-wide on the server (single shared engine — the same shape
/// `statement_timeout` already has), so a SET on one connection
/// applies server-wide until RESET.
///
/// Takes a short engine **read** lock — callers must not hold the
/// engine write lock (the dispatch loop captures this before taking
/// it, same as `session_statement_timeout_ms`).
/// v7.39 (round 190, D13) — client-path fsync with chaos injection.
/// `SPG_FAIL_FSYNC_AT=K` makes the K-th call (1-based, process-wide)
/// fail once with an injected EIO; unset costs one branch.
/// v7.39 (round 438) — always-on WAL commit-path counters.
///
/// The 2026-07-25 audit found SPGS losing 20x to PG18 on `tx_batch_100`
/// (BEGIN + 100 INSERTs + COMMIT), with the same wall time as 100 autocommit
/// INSERTs — i.e. the transaction bought no fsync amortisation, even though
/// `log_wire_statement` is written to skip the fsync while a transaction is
/// open. Wall-clock arithmetic can only *suggest* how many fsyncs ran; these
/// count them. Free when nothing reads them (two relaxed adds on a path that
/// is about to do disk I/O), so they are always on rather than env-gated —
/// a counter you have to remember to enable is a counter you do not have
/// when you need it.
/// v7.39 (round 476) — the WAL file, so `pg_current_wal_lsn()` can report
/// its byte position.
pub(crate) static WAL_PATH: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// The WAL byte position, as `Engine::set_wal_lsn_fn` wants it.
///
/// Reads the file rather than keeping a counter. There are three append
/// paths (`append_wal`, the v3 group append, and the durability marker) and
/// the first cut incremented a counter in only one of them — the LSN then
/// froze the moment traffic took the group-commit route, which is the route
/// the panel uses. The file's length cannot be forgotten by a new path.
/// `pg_current_wal_lsn()` is a monitoring call, not a hot path, so the stat
/// is affordable; 0 when there is no WAL, which is the honest answer there.
///
/// 9.2.0 — plus where the file sits in the LSN space, so the position
/// does not go back to 0 at a checkpoint (see `wal_file`). Read twice
/// around the stat: a checkpoint in between would pair the new file's
/// length with the old file's base.
pub(crate) fn wal_lsn_position() -> u64 {
    use crate::wal_file::WAL_LSN_BASE;
    use std::sync::atomic::Ordering;
    loop {
        let base = WAL_LSN_BASE.load(Ordering::Acquire);
        let len = WAL_PATH
            .get()
            .and_then(|p| std::fs::metadata(p).ok())
            .map_or(0, |m| m.len());
        if WAL_LSN_BASE.load(Ordering::Acquire) == base {
            return len.wrapping_add(base);
        }
    }
}

pub(crate) static WAL_APPENDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub(crate) static WAL_FSYNCS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// v7.39 (round 438) — one stderr line per fsync when `SPG_WAL_TRACE=1`.
/// Off by default (one relaxed load of a `OnceLock<bool>`), so a perf run
/// can count fsyncs exactly instead of inferring the count from wall time.
pub(crate) fn trace_wal_counters(site: &str) {
    // `SPG_WAL_TRACE=1` → stderr. `SPG_WAL_TRACE=<path>` → append to that
    // file, which is what a bench harness needs: it owns the child's stderr
    // for its own handshake and would otherwise drop (or block on) the trace.
    static DEST: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    let Some(dest) = DEST
        .get_or_init(|| std::env::var("SPG_WAL_TRACE").ok().filter(|v| v != "0"))
        .as_deref()
    else {
        return;
    };
    let (a, f) = wal_counters();
    // v7.38.2 (R2 S3.1) — the same trace line carries the lock-wait
    // counters so one grep prices fsyncs AND poll-retries per window.
    let r = crate::LOCK_WAIT_RETRIES.load(std::sync::atomic::Ordering::Relaxed);
    let s = crate::LOCK_WAIT_SLEEP_US.load(std::sync::atomic::Ordering::Relaxed);
    let line =
        format!("[wal-trace] {site} appends={a} fsyncs={f} lock_retries={r} lock_sleep_us={s}\n");
    if dest == "1" {
        eprint!("{line}");
    } else if let Ok(mut fh) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dest)
    {
        use std::io::Write as _;
        let _ = fh.write_all(line.as_bytes());
    }
}

/// `(appends, fsyncs)` since process start.
#[must_use]
pub(crate) fn wal_counters() -> (u64, u64) {
    (
        WAL_APPENDS.load(std::sync::atomic::Ordering::Relaxed),
        WAL_FSYNCS.load(std::sync::atomic::Ordering::Relaxed),
    )
}

/// v7.39 (round 702-SW) — the WAL's durability primitive, in one place.
///
/// On macOS, `File::sync_data` asks for `F_FULLFSYNC` — a full barrier to
/// the drive's media, measured at **4.08 ms** per call on the testbed. The
/// same box answers `F_BARRIERFSYNC` in **0.37 ms**: writes are ordered and
/// flushed with a barrier token, without waiting for the media confirmation.
/// That one primitive was the whole of the write-path red line: 100
/// autocommit INSERTs cost 511 ms here against PG18's 145 over the same
/// wire, and 100 × (4.08 − 0.37) is the difference.
///
/// Choosing the cheaper barrier is not a durability retreat relative to
/// what SPG competes with — it is the same platform-default philosophy PG
/// itself applies. PG's `wal_sync_method` on macOS defaults to plain
/// `fdatasync`, which forces no drive barrier AT ALL (its `fsync_writethrough`
/// = F_FULLFSYNC exists and is not the default); SQLite's WAL makes the
/// same choice. F_BARRIERFSYNC is *stronger* than both defaults.
///
/// `SPG_WAL_FULLFSYNC=1` opts back into F_FULLFSYNC for deployments that
/// want the media confirmation — the strict direction, so an env var is the
/// right channel. The fast path is the default, per the sealed-fix rule.
/// A failing fcntl (filesystem without barrier support) falls back to
/// `sync_data` on the spot.
// The one unsafe is the `fcntl` FFI call itself — same class as the
// `statvfs` in `wal_volume_free_bytes`, and just as self-contained: a raw
// fd in, an int out, no memory crosses the boundary.
#[allow(unsafe_code)]
pub(crate) fn wal_sync(f: &std::fs::File) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        static FULL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let force_full =
            // v7.38.18 (G5) — one reading for every boolean switch:
            // `false` used to mean ON here, because only `0` was off.
            *FULL.get_or_init(|| {
                crate::wal_fullfsync_from(std::env::var(crate::WAL_FULLFSYNC_ENV).ok().as_deref())
            });
        if !force_full {
            use std::os::fd::AsRawFd as _;
            // libc has no F_BARRIERFSYNC constant; Apple's fcntl.h says 85.
            const F_BARRIERFSYNC: libc::c_int = 85;
            let rc = unsafe { libc::fcntl(f.as_raw_fd(), F_BARRIERFSYNC) };
            if rc != -1 {
                return Ok(());
            }
            // Unsupported filesystem — take the full barrier instead.
        }
    }
    f.sync_data()
}

fn client_fsync(state: &ServerState, f: &std::fs::File) -> std::io::Result<()> {
    static FSYNC_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    WAL_FSYNCS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    trace_wal_counters("client_fsync");
    if let Some(us) = state.chaos.fsync_delay_us {
        std::thread::sleep(std::time::Duration::from_micros(us));
    }
    if let Some(k) = state.chaos.fail_fsync_at {
        let n = FSYNC_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        if n == k {
            return Err(std::io::Error::other(
                "chaos: injected fsync failure (SPG_FAIL_FSYNC_AT)",
            ));
        }
    }
    wal_sync(f)
}

pub(crate) fn session_sync_commit(state: &ServerState) -> bool {
    state.engine.read().map_or_else(
        |_| !synchronous_commit_disabled(),
        |e| engine_sync_commit(&e),
    )
}

/// Whether the session the calling thread acts for commits synchronously:
/// its `synchronous_commit`, else the process default.
pub(crate) fn engine_sync_commit(engine: &spg_engine::Engine) -> bool {
    match engine.session_param("synchronous_commit") {
        Some(v) => !matches!(v.to_ascii_lowercase().as_str(), "off" | "false" | "0"),
        None => !synchronous_commit_disabled(),
    }
}

/// Whether the leader commits and logs a queued task that answered
/// `result`: a write, or DML that answered rows (`RETURNING`).
pub(crate) fn queued_task_is_logged(
    sql: &str,
    result: &Result<QueryResult, spg_engine::EngineError>,
) -> bool {
    matches!(result, Ok(QueryResult::CommandOk { .. }))
        || (matches!(result, Ok(QueryResult::Rows { .. })) && crate::sql_is_dmlish(sql))
}

pub(crate) fn append_wal_v3_group(
    state: &ServerState,
    entries: &[Vec<u8>],
    sync: bool,
) -> std::io::Result<()> {
    let end = write_wal_group(state, entries)?.end;
    if sync {
        wal_flush_to(state, end)
    } else {
        state
            .async_commit_dirty
            .store(true, std::sync::atomic::Ordering::Release);
        Ok(())
    }
}

/// Write already-framed records to the WAL in one piece without syncing
/// them; the byte range they occupy.
pub(crate) fn write_wal_group(
    state: &ServerState,
    entries: &[Vec<u8>],
) -> std::io::Result<std::ops::Range<u64>> {
    let Some(wal) = state.wal.as_ref() else {
        return Ok(0..0);
    };
    if state
        .wal_poisoned
        .load(std::sync::atomic::Ordering::Acquire)
    {
        return Err(wal_poisoned_error());
    }
    if entries.is_empty() {
        let f = wal
            .lock()
            .map_err(|_| std::io::Error::other("wal mutex poisoned"))?;
        let end = f.end_lsn()?;
        return Ok(end..end);
    }
    let total: usize = entries.iter().map(Vec::len).sum();
    let mut batched = Vec::with_capacity(total + 16);
    let mut f = wal
        .lock()
        .map_err(|_| std::io::Error::other("wal mutex poisoned"))?;
    // 9.2.0 — the run's first statement is preceded by its RUN_START.
    let starts_run = !state
        .wal_run_started
        .load(std::sync::atomic::Ordering::Relaxed);
    if starts_run {
        batched.extend_from_slice(&crate::wal_session::encode_run_start()?);
    }
    for e in entries {
        batched.extend_from_slice(e);
    }
    if let Some(quota) = state.chaos.wal_quota_bytes {
        let current = f.metadata().map_or(0, |m| m.len());
        if current.saturating_add(batched.len() as u64) > quota {
            return Err(std::io::Error::new(
                std::io::ErrorKind::StorageFull,
                format!(
                    "wal quota exceeded: cur={current} + {} > quota={quota} (SPG_FAIL_WAL_QUOTA_BYTES)",
                    batched.len()
                ),
            ));
        }
    }
    if let Some(min_free) = state.limits.wal_min_free_bytes
        && let Some(wal_path) = state.wal_path.as_deref()
    {
        let free = wal_volume_free_bytes(wal_path)?;
        if free < min_free {
            return Err(std::io::Error::new(
                std::io::ErrorKind::StorageFull,
                format!(
                    "WAL volume below water-mark: free={free} < SPG_WAL_MIN_FREE_BYTES={min_free}"
                ),
            ));
        }
    }
    // v7.39 (round 190, D13) — remember the pre-append length so a
    // failed fsync can truncate its own bytes back off. Pre-r190 the
    // in-memory rollback left the group's bytes in the file, the NEXT
    // successful fsync made them durable, and replay resurrected the
    // rolled-back statements (silent-wrong, r190 chaos pin).
    let pre_append_len = f.metadata()?.len();
    // 9.0.4 — a FAILED write leaves what it managed to write. `write_all`
    // can return an error after some of the bytes have landed, and on
    // ENOSPC it does: the WAL then holds a half-record, the next
    // successful append lands behind it, and recovery reads the
    // half-record's length across into it —
    //
    //   spg-server: fatal: WAL CRC mismatch at offset 879201 … refusing
    //   to replay
    //
    // — so the database did not come up again at all. Measured by
    // `xtests/gates/g5-diskfull.sh` on the published 9.0.3 against
    // PostgreSQL 18.6, which takes the same filling, the same freeing
    // and the same restart in its stride. The rollback the fsync path
    // has always done belongs here too.
    if let Err(e) = f.write_all(&batched) {
        let _ = f.set_len(pre_append_len);
        return Err(e);
    }
    if starts_run {
        state
            .wal_run_started
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
    tee(&batched);
    Ok(f.lsn_at(pre_append_len)..f.lsn_at(pre_append_len + batched.len() as u64))
}

/// v6.10.6 — best-effort WAL tee. When `SPG_WAL_TEE_PATH` is set, the
/// bytes just appended to the WAL are appended to the tee path too, so an
/// offline observer can mirror the WAL stream without intercepting the
/// primary durability path. Failures are logged + swallowed: the primary
/// WAL append has already succeeded; a tee outage must not roll back
/// committed state.
///
/// 9.2.0 — called by every append, under the WAL mutex so the tee holds
/// the records in WAL order. Only the commit queue's group append called
/// it, and since statements are logged one by one under the lock they ran
/// under, a transaction's records never reached the tee (85 of 431 bytes).
fn tee(bytes: &[u8]) {
    if let Some(tee_path) = wal_tee_path()
        && let Err(e) = append_to_tee(tee_path, bytes)
    {
        eprintln!("spg-server: WAL tee append to {tee_path:?} failed: {e}");
    }
}

/// v6.10.6 — read `SPG_WAL_TEE_PATH` once + cache. Returns
/// `Some(&str)` to a 'static path string when the env is set,
/// `None` otherwise.
pub(crate) fn wal_tee_path() -> Option<&'static str> {
    static CACHED: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    CACHED
        .get_or_init(|| env::var("SPG_WAL_TEE_PATH").ok().filter(|s| !s.is_empty()))
        .as_deref()
}

/// v6.10.6 — append `bytes` to the tee file. Opens with O_APPEND
/// + creates if missing. Does NOT fsync — the tee is a
/// best-effort mirror, not a durability surface. (Operators
/// fronting the tee with a remote-mounted filesystem get
/// "sync-after-batch" semantics from the OS's page cache
/// flush.)
pub(crate) fn append_to_tee(path: &str, bytes: &[u8]) -> std::io::Result<()> {
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    f.write_all(bytes)
}

/// v4.42 — `io::Error` is intentionally not `Clone` (the OS error
/// inside it isn't reproducible by value-copy alone), but the
/// commit-barrier leader has to fan one fsync outcome out to N
/// `CommitTask::ack` channels. Reconstruct with the same
/// `ErrorKind` and the original `Display` representation. The
/// chaos test asserts the *kind* is `StorageFull` (so quota-
/// exceeded fan-out is recognisable as ENOSPC by every writer),
/// which this preserves.
pub(crate) fn clone_io_err(e: &std::io::Error) -> std::io::Error {
    std::io::Error::new(e.kind(), e.to_string())
}

/// v4.42 — read `SPG_COMMIT_GROUP_MAX` at queue-pull time so the
/// bench knob can change between connections without a restart.
/// Unset / unparseable / zero → fall back to
/// `DEFAULT_COMMIT_GROUP_MAX`.
pub(crate) fn commit_group_max() -> usize {
    parse_env_usize("SPG_COMMIT_GROUP_MAX").unwrap_or(DEFAULT_COMMIT_GROUP_MAX)
}

/// v4.42 — micro-spin window the leader gives concurrent writers
/// to populate the queue before forming a group. Read fresh from
/// the env on every leader iteration so a benchmark can flip it
/// without a server restart. Mirrors PG's `commit_delay`: zero
/// means "ship what's already queued" (the honest single-client
/// default — group of 1 always, no latency tax), positive N means
/// "spin-wait up to N µs for the queue to fill toward
/// `SPG_COMMIT_GROUP_MAX`". The sweep + multi-client SLO smoke
/// set this to ~200 µs because on macOS APFS a single fsync is
/// ~milliseconds — a 200 µs spin is well under that cost and
/// pays for itself by letting 4-16 writers share one fsync.
///
/// v7.38.22 — that advice is measurably wrong on this box, and two
/// instruments followed it.
///
/// `concurrent_sweep`, three runs each, median aggregate r/s:
///
/// ```text
///   clients   adaptive (default)   pinned 0   pinned 200 us
///         1                 4776       4809            1256
///         4                 7894       7890            2839
///         8                14850      14697            5663
/// ```
///
/// The spin does not pay for itself; it costs 2.6-3.8x. The reason is
/// that these writers are a CLOSED loop — each sends its next statement
/// only after the last one returns — so nobody arrives DURING the wait.
/// What fills the queue is the leader's own fsync: the other writers
/// pile up behind it while it runs. The fsync IS the window, and adding
/// another one in front of it only delays the group.
///
/// The adaptive window lands within 1% of zero at every client count,
/// which is the same thing said in numbers. Nothing here argues for
/// changing the controller; it argues against pinning it, which is what
/// the group-commit SLO gate and `concurrent_sweep` both did while
/// claiming to measure group commit.
pub(crate) fn commit_delay_us() -> u64 {
    parse_env_u64("SPG_COMMIT_DELAY_US").unwrap_or(0)
}

/// v7.39 (round 741, S15/B4) — the ADAPTIVE coalescing window, in
/// microseconds. PG's `commit_delay` is a hand-tuned constant; this one
/// steers itself by the only signal that matters — did the last group
/// actually coalesce? AIMD: a group of >= 2 doubles the window (from a
/// 25 µs floor) up to 200 µs — half an F_BARRIERFSYNC, so one merged
/// writer already pays for the wait — and a group of 1 halves it back
/// toward zero, which is why a serial single client (whose waits can
/// never see a second task) decays to the zero-latency shape within a
/// few statements. An explicit SPG_COMMIT_DELAY_US pins the window and
/// disables adaptation entirely.
pub(crate) static ADAPTIVE_COMMIT_WINDOW_US: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

/// v7.39 (round 741) — ground truth for the S15 bench: how many tasks
/// each finished group carried, split into "flushed alone" vs
/// "coalesced", plus the coalesced task total. (The S14 lesson: green
/// output cannot distinguish an engaged optimisation from a silent
/// fallback; counters can.)
pub(crate) static COMMIT_GROUPS_SOLO: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
pub(crate) static COMMIT_GROUPS_COALESCED: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
pub(crate) static COMMIT_TASKS_COALESCED: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

/// The window the leader actually uses this round.
fn effective_commit_delay_us() -> u64 {
    let explicit = parse_env_u64("SPG_COMMIT_DELAY_US");
    match explicit {
        Some(v) => v,
        None => ADAPTIVE_COMMIT_WINDOW_US.load(std::sync::atomic::Ordering::Relaxed),
    }
}

/// AIMD update after a group of `n` tasks ships. No-op when the
/// operator pinned the window.
fn adapt_commit_window(n: usize) {
    use std::sync::atomic::Ordering;
    if parse_env_u64("SPG_COMMIT_DELAY_US").is_some() {
        return;
    }
    let cur = ADAPTIVE_COMMIT_WINDOW_US.load(Ordering::Relaxed);
    let next = if n >= 2 {
        (cur.max(25)).saturating_mul(2).min(200)
    } else {
        cur / 2
    };
    ADAPTIVE_COMMIT_WINDOW_US.store(next, Ordering::Relaxed);
}

/// v4.42 — push a `CommitTask` onto the commit-barrier queue and
/// decide whether the caller becomes the leader. Returns `true`
/// iff the latching `leader_active` flag flipped from `false` to
/// `true` on this push (= caller is now responsible for driving
/// `run_leader_commit_round`). Returns `false` if another writer
/// is already leading; the caller then waits on its `ack` channel
/// for that leader to commit (or roll back) its task.
pub(crate) fn enqueue_commit_task(state: &ServerState, task: CommitTask) -> bool {
    let mut q = state
        .commit_queue
        .lock()
        .expect("commit queue mutex poisoned");
    q.pending.push_back(task);
    if q.leader_active {
        false
    } else {
        q.leader_active = true;
        true
    }
}

/// v4.42 — leader loop. Runs while `leader_active` is true and
/// pulls one *group* per iteration (up to `commit_group_max()`
/// tasks). Each iteration runs the classic group commit shape,
/// but **sequentially** under one engine write lock so per-task
/// mutations accumulate into shared catalog state (the previous
/// two-phase prepare/install design lost rows: each task's BEGIN
/// cloned the *same* pre-group catalog into its slot, so when
/// COMMIT moved each slot's catalog over `self.catalog` only the
/// last task's slot survived).
///
/// 1. **Snapshot pre-image** — `engine.catalog().clone()`. After
///    the v4.39/v4.40 persistent migration this is an O(1)
///    Arc bump, so the pre-image carries no per-row cost.
///
/// 2. **Sequential prepare + in-memory commit** — for each task:
///    `alloc_tx_id` → `BEGIN` → `execute_in(sql)` → encode v3
///    WAL bytes → `COMMIT` (merges the slot's catalog over
///    `self.catalog`, so the next task's BEGIN sees this task's
///    row). Tasks that fail any step are `ROLLBACK`-ed in
///    isolation and acked with their own error; surviving tasks
///    collect into a `prepared` list keyed by `wal_bytes`.
///
/// 3. **Audit + write, still under the engine lock** — concat survivors'
///    framed v3 bytes and write them in one piece
///    (`audit_and_write_group`). Quota / disk-water-mark checks happen
///    once for the whole batch; if it does not fit, or the audit
///    append fails, the catalog goes back to the pre-image before the
///    lock is released, so every survivor is rolled back together (the
///    multi-client ENOSPC fan-out invariant
///    `chaos_disk_full_multi_client_group_rollback_all_writers` pins)
///    and nothing another connection did is touched. Engine lock
///    released.
///
/// 4. **Group fsync** — `wal_flush_to`, outside the engine lock; one
///    fsync can cover this group and whatever other connections wrote
///    meanwhile. A failed fsync leaves the WAL refusing writes until a
///    restart (the in-memory state can no longer be rolled back: others
///    may have run on top of it).
///
/// 5. **Ack survivors** — every prepared task is acked here
///    whether fsync succeeded or failed; the dispatch thread's
///    `recv` is the durability contract.
///
/// Rolling drain: after step 5 (or whenever the queue is empty),
/// re-check `state.commit_queue.pending` under the mutex; if
/// new tasks arrived during fsync, loop and form the next group;
/// if not, flip `leader_active = false` and return.
///
/// The function naturally runs >100 lines because group commit's
/// five stages (drain → prepare/in-memory-commit → batched fsync
/// → rollback-on-fail → ack) all touch shared state under the
/// same engine write lock and the same loop iteration; splitting
/// them into helpers would only scatter the control flow.
#[allow(clippy::too_many_lines)]
/// One task of a commit group that executed and is waiting for its
/// record to be written.
struct Prepared {
    task: CommitTask,
    result: QueryResult,
    wal_bytes: Vec<u8>,
}

/// The group's audit entries, then its WAL records, under the engine
/// lock the group ran under. On a failure of either, the catalog goes
/// back to `pre` — nothing else can have run on top of it yet — and the
/// error is what every member is answered with.
///
/// r1055 (D29) — ack ⇒ durable AND audited; error ⇒ NO effect. The audit
/// entry lands BEFORE any WAL byte, so an audit failure leaves the WAL
/// untouched and the client's error truthfully means "nothing happened".
fn audit_and_write_group(
    state: &ServerState,
    engine: &mut Engine,
    prepared: &[Prepared],
    pre: spg_storage::Catalog,
) -> std::io::Result<std::ops::Range<u64>> {
    if state.audit_path.is_some() {
        let mut appended_any = false;
        for p in prepared {
            if !matches!(
                p.result,
                QueryResult::CommandOk {
                    modified_catalog: true,
                    ..
                }
            ) {
                continue;
            }
            if let Err(e) = crate::append_audit_pub(state, &p.task.sql) {
                engine.replace_catalog(pre);
                if appended_any {
                    // The chain already carries entries for statements this
                    // rollback annuls. One honest annul note keeps it
                    // verifiable; best-effort, since a broken audit device
                    // may not take it either.
                    let _ = crate::append_audit_pub(
                        state,
                        "-- spg: audit annul — preceding group rolled back (audit append failure before WAL)",
                    );
                }
                return Err(e);
            }
            appended_any = true;
        }
    }
    let entries: Vec<Vec<u8>> = prepared.iter().map(|p| p.wal_bytes.clone()).collect();
    match write_wal_group(state, &entries) {
        Ok(range) => Ok(range),
        Err(e) => {
            engine.replace_catalog(pre);
            if state.audit_path.is_some() {
                let _ = crate::append_audit_pub(
                    state,
                    "-- spg: audit annul — preceding group rolled back (WAL append failure)",
                ); // best-effort, as above
            }
            Err(e)
        }
    }
}

pub(crate) fn run_leader_commit_round(state: &ServerState) {
    // Per-task scratch carried through the leader's pipeline:
    // declared at module-scope shape so clippy doesn't trip on
    // items-after-statements inside the loop body.
    let group_max = commit_group_max();
    loop {
        // v7.39 (round 741, S15/B4) — re-read per round: the window
        // adapts between rounds.
        let delay_us = effective_commit_delay_us();
        // ----- 1. Pull one group under the queue lock -----
        //
        // First check non-blocking. If pending is already full or
        // delay_us = 0 (honest single-client default), batch what's
        // there and run the group immediately — group of 1 in the
        // common single-client case, exactly matches the v4.41.1
        // latency shape with no extra wait.
        //
        // If pending is short and delay_us > 0, spin-yield up to
        // `delay_us` microseconds for concurrent writers to push
        // more tasks. Spinning (not sleeping) keeps the wakeup
        // latency sub-microsecond — critical on macOS APFS where
        // a single fsync is multiple milliseconds: a 200 µs spin
        // is cheap insurance to coalesce 4-16 writers into one
        // fsync.
        let group: Vec<CommitTask> = {
            let mut q = state
                .commit_queue
                .lock()
                .expect("commit queue mutex poisoned");
            if delay_us > 0 && q.pending.len() < group_max {
                let deadline = Instant::now() + Duration::from_micros(delay_us);
                while q.pending.len() < group_max && Instant::now() < deadline {
                    drop(q);
                    thread::yield_now();
                    q = state
                        .commit_queue
                        .lock()
                        .expect("commit queue mutex poisoned");
                }
            }
            if q.pending.is_empty() {
                // No more work: drop the leader baton inside the
                // critical section so the next push can claim it
                // atomically.
                q.leader_active = false;
                return;
            }
            let take = q.pending.len().min(group_max);
            q.pending.drain(..take).collect()
        };
        // v7.39 (round 741) — steer the window and record ground truth.
        {
            use std::sync::atomic::Ordering;
            if group.len() >= 2 {
                COMMIT_GROUPS_COALESCED.fetch_add(1, Ordering::Relaxed);
                COMMIT_TASKS_COALESCED.fetch_add(group.len() as u64, Ordering::Relaxed);
            } else {
                COMMIT_GROUPS_SOLO.fetch_add(1, Ordering::Relaxed);
            }
            adapt_commit_window(group.len());
        }

        // ----- 2. Sequential prepare + in-memory commit -----
        //
        // v7.39 (round 194) — each task executes as a plain
        // AUTOCOMMIT statement (`execute_in` with no BEGIN/COMMIT).
        // The v4.42 BEGIN + sql + COMMIT wrap routed every queued
        // write through the engine's TRANSACTION path — shadow
        // catalog + RC rebase — which replays the statement's whole
        // write-set at commit: O(rows) on top of the write itself.
        // Once r178 routed pgwire's bare DML through this queue, a
        // 20k-row UPDATE went 25 ms → 1.9 s and a 1k-row
        // delete+reinsert 2 ms → 205 ms on the wire panel. A single
        // autocommit statement is already atomic (the engine rolls a
        // failed statement back itself), so per-task isolation needs
        // no tx wrap, and a failed audit or WAL write still restores
        // the whole group via the pre-image (`audit_and_write_group`).
        let mut prepared: Vec<Prepared> = Vec::with_capacity(group.len());
        let written: Option<(std::io::Result<std::ops::Range<u64>>, spg_storage::Catalog)> = {
            let Ok(mut engine) = state.engine.write() else {
                // Engine lock poisoned — fatal, server can't make
                // progress. Drop the group (auto-closes every
                // task's ack channel; dispatch threads see
                // `RecvError` and surface a clean io error to
                // their clients) and release the leader baton so
                // future arrivals don't deadlock waiting for a
                // dead leader.
                drop(group);
                if let Ok(mut q) = state.commit_queue.lock() {
                    q.leader_active = false;
                }
                return;
            };
            // A pointer copy per table. Until 9.1.0 this comment said
            // "O(1)", which was true of the ROWS (persistent backing
            // since v4.39) and not of the tables around them: each
            // clone deep-copied every table's schema and index
            // definitions, and on a 26-table schema that clone was the
            // largest single cost of a one-row UPDATE (~110 µs of
            // ~280). Tables are copy-on-write now; see `Catalog::tables`.
            let pre = engine.catalog().clone();
            let own_session = engine.current_session();
            for task in group {
                // 9.0.4 — the statement starts HERE, on the leader's
                // thread, so the instant and the random state recorded
                // below are the ones it goes on to draw from:
                // `execute_in_with_cancel`'s own guard is a no-op
                // inside this one.
                // 9.2.0 — and in ITS connection's session: its search
                // path, its time zone, its temporary tables. The leader ran
                // every task in whichever session happened to be current,
                // which put 1,301 of 1,922 concurrent INSERTs from two
                // search paths into the other one's schema.
                engine.set_current_session(task.session);
                let _task_clock = engine.begin_statement();
                let volatiles = engine.statement_volatiles();
                // r194 — encode the WAL frame BEFORE executing: it
                // depends only on the SQL text, and an autocommit
                // statement can't be rolled back individually after
                // the fact (the old tx wrap could). A failed encode
                // now skips the task with zero side effects.
                let encoded = if task.mysql {
                    encode_wal_auto_commit_sql_mysql(&task.sql, &state.metrics)
                } else {
                    encode_wal_auto_commit_sql_metrics(&task.sql, &state.metrics)
                };
                // 9.2.0 — whose statement it is, then what it drew from,
                // then the statement.
                let prefix = if task.tagged {
                    crate::wal_session::session_records(
                        state,
                        task.session,
                        None,
                        &engine,
                        false,
                        &task.sql,
                    )
                } else {
                    Ok(Vec::new())
                };
                let wal_bytes = match prefix.and_then(|p| encoded.map(|b| (p, b))) {
                    Ok((mut framed, b)) => {
                        framed.extend_from_slice(&encode_wal_volatile_inputs(volatiles));
                        framed.extend_from_slice(&b);
                        framed
                    }
                    Err(e) => {
                        let _ = task.ack.send(CommitResult {
                            result: Err(spg_engine::EngineError::Unsupported(format!(
                                "WAL encode failed: {e}"
                            ))),
                            wal_outcome: Err(e),
                            audited: false,
                        });
                        continue;
                    }
                };
                let tx_id = engine.alloc_tx_id();
                let exec_res = engine.execute_in_with_cancel(
                    &task.sql,
                    tx_id,
                    spg_engine::CancelToken::from_flag(&task.cancel_flag),
                );
                // v7.39 (round 178) — a DML with RETURNING answers
                // `Rows`, not `CommandOk`. Pre-r178 the leader treated
                // ANY non-CommandOk as a failed slot and ROLLBACK-ed it
                // while the dispatch thread still returned the rows to
                // the client: a silent-wrong (acked write, data gone).
                // Rows from a DML-shaped statement now commit + WAL
                // like any other write; Rows from a non-DML text (a
                // read that slipped past sql_is_read_only) keep the
                // old rollback path, which is harmless for a read.
                let commit_worthy = queued_task_is_logged(&task.sql, &exec_res);
                if !commit_worthy {
                    // SQL itself failed (parse / type / cancel) — a
                    // failed autocommit statement rolled itself back
                    // in the engine (r194: no tx wrap to discard);
                    // ack with the engine error.
                    let _ = tx_id;
                    let _ = task.ack.send(CommitResult {
                        result: exec_res,
                        wal_outcome: Ok(()),
                        audited: false,
                    });
                    continue;
                }
                // r194 — no COMMIT step: the autocommit statement
                // already applied to `engine.catalog` (the next
                // task sees its effects directly).
                prepared.push(Prepared {
                    task,
                    result: exec_res.unwrap(),
                    wal_bytes,
                });
            }
            engine.set_current_session(own_session);
            if prepared.is_empty() {
                None
            } else {
                // 9.2.0 — audited and written while the engine lock is
                // still held, so the group's records sit in the log in the
                // order the group ran relative to every other connection,
                // and a failure here can put the catalog back before
                // anyone else has run on top of it. Both used to happen
                // after the lock was released: another connection's
                // record could land first, and the rollback replaced the
                // catalog wholesale, erasing whatever had committed in
                // between.
                let undo = pre.clone();
                let written = audit_and_write_group(state, &mut engine, &prepared, pre);
                if written.is_ok()
                    && let Ok(mut here) = state.wal_sessions_here.lock()
                {
                    here.extend(
                        prepared
                            .iter()
                            .filter(|p| p.task.tagged)
                            .map(|p| p.task.session),
                    );
                }
                Some((written, undo))
            }
        }; // engine write lock released here

        let Some((written, pre)) = written else {
            // Whole group failed prepare; nothing to write.
            continue;
        };
        let leader_audits = state.audit_path.is_some();
        // ----- 3. Group fsync, outside the engine lock -----
        // v7.37.15 (r172) — a group syncs iff any member's session wants
        // synchronous_commit; a mixed group's fsync covers the async
        // members for free, as PostgreSQL's group flush does.
        let want_sync = prepared.iter().any(|p| p.task.sync_commit);
        let wal_outcome: std::io::Result<()> = match written {
            Ok(range) if want_sync => match wal_flush_to(state, range.end) {
                Ok(()) => Ok(()),
                Err(e) => {
                    // The group's records did not reach the disk. When they
                    // were the last thing written, memory goes back with
                    // them; either way every member is told it failed.
                    if let Ok(mut engine) = state.engine.write() {
                        undo_unsynced_group(state, &mut engine, range.start, range.end, pre);
                        // Their SESSION_OPEN records may have been cut with
                        // the group: have them describe themselves again.
                        if let Ok(mut here) = state.wal_sessions_here.lock() {
                            for p in prepared.iter().filter(|p| p.task.tagged) {
                                here.remove(&p.task.session);
                            }
                        }
                    }
                    Err(e)
                }
            },
            Ok(_) => {
                state
                    .async_commit_dirty
                    .store(true, std::sync::atomic::Ordering::Release);
                Ok(())
            }
            Err(e) => Err(e),
        };

        // ----- 4. Ack -----
        // Dispatch checks `wal_outcome` first, so a statement whose
        // record did not become durable is answered with the WAL error.
        //
        // v6.10.0 — also fan out each successfully-committed SQL
        // to the pubsub side-channel. Fires only when WAL fsync
        // succeeded (no point publishing a record that hasn't
        // landed on disk).
        let wal_ok = wal_outcome.is_ok();
        for p in prepared {
            let cloned_wal = match &wal_outcome {
                Ok(()) => Ok(()),
                Err(e) => Err(clone_io_err(e)),
            };
            if wal_ok {
                pubsub::publish_sql(&p.task.sql);
            }
            let _ = p.task.ack.send(CommitResult {
                result: Ok(p.result),
                wal_outcome: cloned_wal,
                audited: leader_audits,
            });
        }
        // loop back to pull the next group (rolling drain).
    }
}

/// v7.39 (round 250) — one explicit fsync of the WAL file, used by the
/// COPY `ON_ERROR SET_NULL` path: its rows append per-row without sync
/// (the extension's contract is per-row autocommit, not one
/// transaction), so the COPY's CommandComplete anchors durability with
/// a single fsync here instead.
pub(crate) fn wal_fsync_now(state: &ServerState) -> std::io::Result<()> {
    let Some(wal) = state.wal.as_ref() else {
        return Ok(());
    };
    let f = wal
        .lock()
        .map_err(|_| std::io::Error::other("wal mutex poisoned"))?;
    client_fsync(state, &f)
}

pub(crate) fn append_wal(state: &ServerState, sql: &str, sync: bool) -> std::io::Result<()> {
    append_wal_dialect(state, &[], sql, sync, false)
}

/// v7.39.2 — `mysql` records that the statement ran in the MySQL
/// dialect, so recovery re-parses it the same way.
///
/// Recovery replays the SQL TEXT and the recovering engine speaks
/// PostgreSQL, so `CREATE TABLE t (a TINYINT)` from a MySQL session
/// came back as `smallint` — in `SHOW CREATE TABLE`, in `DESCRIBE` and
/// in `information_schema` alike. Measured on 7.39.1, together with
/// `MEDIUMINT` → `int`, a declared `TIMESTAMP` → `datetime`, and
/// `DATETIME(3)` losing its precision and storing microseconds again.
/// A `mysqldump` taken after a bounce wrote a different schema from the
/// one that had been created, and nothing said so.
pub(crate) fn append_wal_dialect(
    state: &ServerState,
    prefix: &[u8],
    sql: &str,
    sync: bool,
    mysql: bool,
) -> std::io::Result<()> {
    let end = write_wal_statement(state, prefix, sql, mysql)?;
    if sync {
        wal_flush_to(state, end)
    } else {
        state
            .async_commit_dirty
            .store(true, std::sync::atomic::Ordering::Release);
        Ok(())
    }
}

/// 9.2.0 — the refusal every write gets once an fsync has failed.
fn wal_poisoned_error() -> std::io::Error {
    std::io::Error::other(
        "could not fsync the write-ahead log earlier; this server refuses writes until it is restarted",
    )
}

/// 9.2.0 — make the WAL durable up to `end`, the offset a record's write
/// returned, before its commit is acknowledged.
///
/// Called WITHOUT the engine lock, so other connections go on executing
/// and appending while this waits. Commits that reach the flush lock
/// while an fsync is running find, once it is their turn, that the next
/// fsync already covered them — or they run it for everyone written so
/// far. Until 9.2.0 each COMMIT fsynced inside the WAL mutex, so
/// concurrent commits took their fsyncs one at a time.
///
/// # Errors
/// The fsync's own error; after one, the WAL is cut back to what was
/// durable and every later write is refused (see `wal_poisoned`).
pub(crate) fn wal_flush_to(state: &ServerState, end: u64) -> std::io::Result<()> {
    use std::sync::atomic::Ordering;
    let Some(wal) = state.wal.as_ref() else {
        return Ok(());
    };
    let mut durable = state
        .wal_durable
        .lock()
        .map_err(|_| std::io::Error::other("wal flush mutex poisoned"))?;
    if state.wal_poisoned.load(Ordering::Acquire) {
        return Err(wal_poisoned_error());
    }
    if *durable >= end {
        return Ok(());
    }
    // The file and where it sits cannot change while `durable` is held:
    // a checkpoint takes this lock before it starts a new file.
    let base = crate::wal_file::WAL_LSN_BASE.load(Ordering::Acquire);
    let sync_handle = state
        .wal_sync_clone
        .read()
        .map_err(|_| std::io::Error::other("wal sync handle poisoned"))?
        .clone();
    let synced = match sync_handle {
        Some(f) => f
            .metadata()
            .and_then(|m| client_fsync(state, &f).map(|()| m.len())),
        None => {
            let f = wal
                .lock()
                .map_err(|_| std::io::Error::other("wal mutex poisoned"))?;
            f.metadata()
                .and_then(|m| client_fsync(state, &f).map(|()| m.len()))
        }
    };
    match synced {
        Ok(len) => {
            *durable = len.wrapping_add(base).max(end);
            Ok(())
        }
        Err(e) => {
            state.wal_poisoned.store(true, Ordering::Release);
            if let Ok(f) = wal.lock() {
                // What reached the disk is `durable`; everything after it
                // is unacknowledged, and cutting it keeps a failed commit
                // from coming back at recovery (r190).
                if let Ok(end) = f.end_lsn() {
                    state.wal_cut_from.store(end, Ordering::Release);
                }
                let _ = f.set_len(f.offset_of(*durable)); // the error that matters is `e`
            }
            Err(e)
        }
    }
}

/// 9.2.0 — after a failed fsync, undo a commit group whose records were
/// the only thing the cut removed: its WAL bytes spanned exactly
/// `start..end`, nothing before `start` was waiting for the disk, and
/// nothing was written after `end`. Then the catalog can go back to
/// `pre` and the log is again exactly what memory holds, so writes are
/// accepted again (the r190 contract: a failed write is gone from memory
/// and from recovery, and the server carries on). Otherwise the WAL stays
/// refusing writes. Called with the engine lock held, so nothing runs in
/// between.
pub(crate) fn undo_unsynced_group(
    state: &ServerState,
    engine: &mut Engine,
    start: u64,
    end: u64,
    pre: spg_storage::Catalog,
) -> bool {
    use std::sync::atomic::Ordering;
    let Ok(durable) = state.wal_durable.lock() else {
        return false;
    };
    let only_ours = *durable == start && state.wal_cut_from.load(Ordering::Acquire) == end;
    if only_ours {
        engine.replace_catalog(pre);
        state.wal_poisoned.store(false, Ordering::Release);
    }
    only_ours
}

/// Write one statement's record (and its prefixes) to the WAL without
/// syncing it; the offset the WAL ends at afterwards.
pub(crate) fn write_wal_statement(
    state: &ServerState,
    prefix: &[u8],
    sql: &str,
    mysql: bool,
) -> std::io::Result<u64> {
    let Some(wal) = state.wal.as_ref() else {
        return Ok(0);
    };
    if state
        .wal_poisoned
        .load(std::sync::atomic::Ordering::Acquire)
    {
        return Err(wal_poisoned_error());
    }
    WAL_APPENDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // 9.0.4 — what the statement drew from goes in front of it; see
    // `WAL_V3_TYPE_VOLATILE_INPUTS`. This path runs on the connection's
    // own thread, inside the statement guard the wire opened, so the
    // readings are the statement's.
    // No engine lock here: this runs with it already held on some
    // paths, and both readings live per backend anyway.
    // 9.2.0 — whose statement it is goes first; see `wal_session`.
    let mut entry = prefix.to_vec();
    entry.extend_from_slice(&encode_wal_volatile_inputs(
        spg_engine::statement_volatiles(),
    ));
    if mysql {
        entry.extend_from_slice(&encode_wal_auto_commit_sql_mysql(sql, &state.metrics)?);
    } else {
        entry.extend_from_slice(&encode_wal_record(sql)?);
    }
    let mut f = wal
        .lock()
        .map_err(|_| std::io::Error::other("wal mutex poisoned"))?;
    // 9.2.0 — the run's first statement is preceded by its RUN_START.
    let starts_run = !state
        .wal_run_started
        .load(std::sync::atomic::Ordering::Relaxed);
    if starts_run {
        let mut with_start = crate::wal_session::encode_run_start()?;
        with_start.extend_from_slice(&entry);
        entry = with_start;
    }
    // v4.29 chaos: simulated disk-full. Reject the append before
    // touching the OS so committed state is unaffected. Returned
    // error propagates as a clean ErrorResponse to the client.
    if let Some(quota) = state.chaos.wal_quota_bytes {
        let current = f.metadata().map_or(0, |m| m.len());
        if current.saturating_add(entry.len() as u64) > quota {
            return Err(std::io::Error::new(
                std::io::ErrorKind::StorageFull,
                format!(
                    "wal quota exceeded: cur={current} + {} > quota={quota} (SPG_FAIL_WAL_QUOTA_BYTES)",
                    entry.len()
                ),
            ));
        }
    }
    // v4.33 disk water-mark: when `SPG_WAL_MIN_FREE_BYTES` is set,
    // call statvfs on the WAL volume and refuse the append if free
    // space is below the threshold. Writes return StorageFull; reads
    // continue (this path is write-only). Defaults off — when unset,
    // `state.limits.wal_min_free_bytes` is None and we skip the
    // syscall entirely.
    if let Some(min_free) = state.limits.wal_min_free_bytes
        && let Some(wal_path) = state.wal_path.as_deref()
    {
        let free = wal_volume_free_bytes(wal_path)?;
        if free < min_free {
            return Err(std::io::Error::new(
                std::io::ErrorKind::StorageFull,
                format!(
                    "WAL volume below water-mark: free={free} < SPG_WAL_MIN_FREE_BYTES={min_free}"
                ),
            ));
        }
    }
    // r190 (D13) — same failed-fsync byte rollback as the group path.
    let pre_append_len = f.metadata()?.len();
    // 9.0.4 — a FAILED write leaves what it managed to write. `write_all`
    // can return an error after some of the bytes have landed, and on
    // ENOSPC it does: the WAL then holds a half-record, the next
    // successful append lands behind it, and recovery reads the
    // half-record's length across into it —
    //
    //   spg-server: fatal: WAL CRC mismatch at offset 879201 … refusing
    //   to replay
    //
    // — so the database did not come up again at all. Measured by
    // `xtests/gates/g5-diskfull.sh` on the published 9.0.3 against
    // PostgreSQL 18.6, which takes the same filling, the same freeing
    // and the same restart in its stride. The rollback the fsync path
    // has always done belongs here too.
    if let Err(e) = f.write_all(&entry) {
        let _ = f.set_len(pre_append_len);
        return Err(e);
    }
    tee(&entry);
    if starts_run {
        state
            .wal_run_started
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
    Ok(f.lsn_at(pre_append_len + entry.len() as u64))
}

/// v4.33: free bytes on the filesystem that owns `path`, via
/// `statvfs(2)`. macOS and Linux both expose `statvfs` with
/// compatible field semantics (`f_bavail` × `f_frsize`).
/// `f_bavail` (vs `f_bfree`) excludes blocks reserved for the
/// superuser, which is what an unprivileged write actually has
/// access to — the same number `df` shows in its "Avail" column.
///
/// The `as u64` casts are widening on every supported platform
/// (`fsblkcnt_t`/`c_ulong` are u32 on apple, u64 on linux); pin
/// the lossless-cast lint locally so the same source compiles
/// cleanly on both without per-cfg branches.
#[allow(unsafe_code, clippy::cast_lossless, clippy::useless_conversion)]
pub(crate) fn wal_volume_free_bytes(path: &Path) -> std::io::Result<u64> {
    use std::os::unix::ffi::OsStrExt;
    let bytes = path.as_os_str().as_bytes();
    let mut c_path = Vec::with_capacity(bytes.len() + 1);
    c_path.extend_from_slice(bytes);
    c_path.push(0);
    // SAFETY: `statvfs` reads a NUL-terminated path and writes into
    // the provided buffer. We give it both. The buffer is initialized
    // by the call (the kernel writes every field on success); on
    // failure we return early via the errno check before reading any
    // field. macOS + Linux `libc::statvfs` signatures match.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(c_path.as_ptr().cast(), &raw mut stat) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let bavail = stat.f_bavail as u64;
    let frsize = stat.f_frsize as u64;
    Ok(bavail.saturating_mul(frsize))
}

/// The statement a SQL record carries, decompressed, and whether it was
/// written in the MySQL dialect; `None` for a record that carries none.
/// Recovery, a follower and a publisher all read statements this way.
pub(crate) fn statement_of_record(
    tag: u8,
    payload: &[u8],
    frame_off: usize,
) -> std::io::Result<Option<(String, bool)>> {
    match tag {
        WAL_V3_TYPE_AUTO_COMMIT_SQL => {
            let sql = core::str::from_utf8(payload).map_err(|_| {
                std::io::Error::other("v3 auto_commit_sql payload has non-UTF-8 SQL")
            })?;
            Ok(Some((String::from(sql), false)))
        }
        WAL_V3_TYPE_MYSQL_SQL => {
            // v7.39.2 — replayed in the dialect it was written in, so
            // the column markers a MySQL CREATE TABLE carries survive
            // recovery (see `ReplayState::apply`).
            if payload.is_empty() {
                return Err(std::io::Error::other(format!(
                    "WAL mysql_sql at offset {frame_off}: empty payload"
                )));
            }
            let raw = match payload[0] {
                WAL_COMPRESS_ALGO_NONE => payload[1..].to_vec(),
                WAL_COMPRESS_ALGO_LZSS => {
                    spg_crypto::lzss::decompress(&payload[1..]).map_err(|e| {
                        std::io::Error::other(format!("WAL mysql_sql at offset {frame_off}: {e:?}"))
                    })?
                }
                other => {
                    return Err(std::io::Error::other(format!(
                        "WAL mysql_sql at offset {frame_off}: unknown algo {other:#x}"
                    )));
                }
            };
            let sql = core::str::from_utf8(&raw)
                .map_err(|_| std::io::Error::other("v3 mysql_sql payload has non-UTF-8 SQL"))?;
            Ok(Some((String::from(sql), true)))
        }
        WAL_V3_TYPE_COMPRESSED_SQL => {
            // v6.6.1 — `[algo byte][compressed bytes]`. Decompress
            // via LZSS for algo 0x01, route through Engine::execute.
            if payload.is_empty() {
                return Err(std::io::Error::other(format!(
                    "WAL compressed_sql at offset {frame_off}: empty payload"
                )));
            }
            let algo = payload[0];
            let compressed = &payload[1..];
            let raw_bytes = match algo {
                WAL_COMPRESS_ALGO_LZSS => spg_crypto::lzss::decompress(compressed).map_err(|e| {
                    std::io::Error::other(format!(
                        "WAL compressed_sql at offset {frame_off}: LZSS decompress failed: {e:?}"
                    ))
                })?,
                other => {
                    return Err(std::io::Error::other(format!(
                        "WAL compressed_sql at offset {frame_off}: unknown algo byte {other:#04x}"
                    )));
                }
            };
            let sql = core::str::from_utf8(&raw_bytes).map_err(|_| {
                std::io::Error::other(format!(
                    "WAL compressed_sql at offset {frame_off}: decompressed bytes are not valid UTF-8"
                ))
            })?;
            Ok(Some((String::from(sql), false)))
        }
        _ => Ok(None),
    }
}

/// Replay WAL bytes onto `engine`. Returns the number of entries applied.
/// Handles all three record formats:
///   v1 (≤ v4.36): `[u32 len][len bytes]` — no CRC. bit 31 = 0.
///   v2 (v4.37+):  `[u32 (len | 0x8000_0000)][u32 crc32][len bytes]`.
///                 bit 31 = 1, bit 30 = 0.
///   v3 (v4.41+):  `[u32 (len | 0xC000_0000)][u32 crc32][1 byte type][len bytes payload]`.
///                 bit 31 = 1, bit 30 = 1. The CRC covers
///                 `[type byte || payload]`. Unknown type byte is
///                 fatal — never silently skipped.
/// The format is detected per-record by the sentinel bits; a WAL
/// file that interleaves multiple versions (mid-upgrade) still
/// replays correctly. A truncated trailing entry (e.g. crash mid-
/// append) is dropped with a warning to stderr. Non-truncation
/// errors — engine rejected SQL, bad UTF-8, CRC mismatch, unknown
/// v3 type — are fatal: the operator must inspect.
///
/// v5.4: type-tag dispatch is delegated to `dispatch_v3_record` so
/// new v3 kinds (like `durability_checkpoint`) extend the namespace
/// without inflating this function past the per-function line
/// budget.
/// 9.0.4 / 9.2.0 — `state` holds what the preceding prefix records
/// carried (the volatile inputs, the session and transaction); a SQL
/// record consumes them. Records that are not SQL leave them alone, so a
/// durability marker between a prefix and its statement does not
/// separate them.
pub(crate) fn dispatch_v3_record(
    tag: u8,
    payload: &[u8],
    frame_off: usize,
    engine: &mut Engine,
    state: &mut crate::wal_session::ReplayState,
) -> std::io::Result<bool> {
    match tag {
        WAL_V3_TYPE_VOLATILE_INPUTS => {
            let Ok(arr) = <[u8; 16]>::try_from(payload) else {
                return Err(std::io::Error::other(format!(
                    "WAL volatile_inputs at offset {frame_off} has {}-byte payload (expected 16)",
                    payload.len()
                )));
            };
            let micros = i64::from_le_bytes(arr[..8].try_into().expect("checked len above"));
            let random = u64::from_le_bytes(arr[8..].try_into().expect("checked len above"));
            state.volatiles = Some((micros, random));
            Ok(false)
        }
        WAL_V3_TYPE_AUTO_COMMIT_SQL | WAL_V3_TYPE_MYSQL_SQL | WAL_V3_TYPE_COMPRESSED_SQL => {
            if let Some((sql, mysql)) = statement_of_record(tag, payload, frame_off)? {
                state.apply(engine, &sql, frame_off, mysql)?;
            }
            Ok(true)
        }
        WAL_V3_TYPE_DURABILITY_CHECKPOINT => {
            // v5.4.0 — marker is a no-op during replay (engine state
            // isn't mutated); its purpose is to record "every WAL byte
            // before this marker was fsynced by the flusher at write
            // time." Validate payload shape + cross-check the recorded
            // offset against `frame_off`; a mismatch logs a stderr
            // warning (would indicate WAL relocation) but replay keeps
            // going. `Ok(false)` opts the marker out of the user-SQL
            // applied counter.
            if payload.len() != 8 {
                return Err(std::io::Error::other(format!(
                    "WAL durability_checkpoint at offset {frame_off} has {}-byte payload (expected 8)",
                    payload.len()
                )));
            }
            let arr: [u8; 8] = payload.try_into().expect("checked len above");
            let recorded_off = u64::from_le_bytes(arr);
            let frame_off_u64 = frame_off as u64;
            if recorded_off != frame_off_u64 {
                eprintln!(
                    "spg-server: WAL durability_checkpoint at offset {frame_off} carries recorded_off={recorded_off} — possible WAL relocation; treating marker as no-op"
                );
            }
            Ok(false)
        }
        // 9.2.0 — where the file sits in the LSN space (see `wal_file`),
        // and which table a write writes (for the logical decoder).
        crate::wal_file::WAL_V3_TYPE_ORIGIN | crate::wal_session::WAL_V3_TYPE_TARGET => Ok(false),
        other => {
            if state.dispatch(other, payload, frame_off, engine)? {
                return Ok(false);
            }
            Err(std::io::Error::other(format!(
                "WAL v3 unknown type byte {other:#04x} at offset {frame_off} — refusing to replay"
            )))
        }
    }
}

/// 9.0.4 — what recovery made of a WAL: how many statements it applied,
/// and how many BYTES of the file it was able to read.
///
/// `valid_bytes < bytes.len()` means the tail is damaged and the caller
/// should cut the file there before appending to it again — otherwise
/// the next write lands behind the damage and is lost on the restart
/// after this one.
pub(crate) struct WalReplay {
    pub(crate) applied: usize,
    pub(crate) valid_bytes: usize,
}

pub(crate) fn replay_wal_bytes(bytes: &[u8], engine: &mut Engine) -> std::io::Result<usize> {
    replay_wal_bytes_reporting(bytes, engine).map(|r| r.applied)
}

/// 9.0.4 — does a readable chain of records run from `at` to the end of
/// the file?
///
/// This is what tells a torn TAIL from corruption in the MIDDLE. A write
/// cut short leaves bytes nothing can follow; a bit flipped inside one
/// record leaves every record behind it intact, and those are records
/// the operator has not lost yet. So the first ends recovery and the
/// second refuses to boot, which is the distinction
/// `e2e_chaos::chaos_wal_bit_flip_caught_by_crc32_refuses_to_replay` has
/// pinned since v4.37.
///
/// Framing only — the same header shapes the replay loop reads, and no
/// payload is interpreted.
fn records_follow(bytes: &[u8], at: usize) -> bool {
    let mut cur = at;
    let mut seen = 0usize;
    while cur < bytes.len() {
        if bytes.len() - cur < 4 {
            return false;
        }
        let raw_len = u32::from_le_bytes(bytes[cur..cur + 4].try_into().expect("checked"));
        cur += 4;
        let is_v2 = raw_len & WAL_V2_SENTINEL != 0;
        let is_v3 = is_v2 && (raw_len & WAL_V3_FLAG != 0);
        let len_mask = if is_v3 {
            !(WAL_V2_SENTINEL | WAL_V3_FLAG)
        } else {
            !WAL_V2_SENTINEL
        };
        let len = (raw_len & len_mask) as usize;
        let expected = if is_v2 {
            if bytes.len() - cur < 4 {
                return false;
            }
            let c = u32::from_le_bytes(bytes[cur..cur + 4].try_into().expect("checked"));
            cur += 4;
            Some(c)
        } else {
            None
        };
        let tag = if is_v3 {
            if bytes.len() - cur < 1 {
                return false;
            }
            let t = bytes[cur];
            cur += 1;
            Some(t)
        } else {
            None
        };
        if cur + len > bytes.len() {
            return false;
        }
        if let Some(expected) = expected {
            let payload = &bytes[cur..cur + len];
            let actual = match tag {
                Some(t) => {
                    let mut buf = Vec::with_capacity(1 + payload.len());
                    buf.push(t);
                    buf.extend_from_slice(payload);
                    spg_crypto::crc32::crc32(&buf)
                }
                None => spg_crypto::crc32::crc32(payload),
            };
            if actual != expected {
                return false;
            }
        }
        cur += len;
        seen += 1;
    }
    seen > 0
}

/// As [`replay_wal_bytes`], and says where the readable WAL ends.
pub(crate) fn replay_wal_bytes_reporting(
    bytes: &[u8],
    engine: &mut Engine,
) -> std::io::Result<WalReplay> {
    let mut state = crate::wal_session::ReplayState::default();
    let replay = replay_wal_bytes_with(bytes, engine, &mut state)?;
    // Whatever the log left open ended with the process that wrote it.
    state.finish(engine);
    Ok(replay)
}

/// As [`replay_wal_bytes_reporting`], leaving whatever the log left open
/// in `state`: a follower's log is its primary's, and a transaction open
/// at its end is one the primary is still running, whose remaining
/// records arrive when streaming resumes.
pub(crate) fn replay_wal_bytes_with(
    bytes: &[u8],
    engine: &mut Engine,
    state: &mut crate::wal_session::ReplayState,
) -> std::io::Result<WalReplay> {
    // r1055 (7.38 S3.4) — widen the kill window deterministically: a
    // crash-during-recovery test needs recovery to take long enough
    // to be killed IN, and a sleep per applied frame is the honest
    // way to get there without racing. Registered in the sigil index;
    // absent in production environments, zero cost.
    let pause_ms: u64 = std::env::var("SPG_FAULT_RECOVERY_PAUSE_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut cur = 0;
    let mut applied = 0usize;
    while cur < bytes.len() {
        if bytes.len() - cur < 4 {
            eprintln!(
                "spg-server: WAL truncated at offset {cur} (need 4-byte length, have {})",
                bytes.len() - cur
            );
            break;
        }
        let frame_off = cur;
        let len_arr: [u8; 4] = bytes[cur..cur + 4].try_into().expect("checked");
        let raw_len = u32::from_le_bytes(len_arr);
        cur += 4;
        let is_v2 = raw_len & WAL_V2_SENTINEL != 0;
        let is_v3 = is_v2 && (raw_len & WAL_V3_FLAG != 0);
        // v3 reuses the v2 sentinel bit + adds bit 30; mask both
        // when extracting the length so v3 lengths read correctly.
        let len_mask = if is_v3 {
            !(WAL_V2_SENTINEL | WAL_V3_FLAG)
        } else {
            !WAL_V2_SENTINEL
        };
        let len = (raw_len & len_mask) as usize;
        let expected_crc = if is_v2 {
            if bytes.len() - cur < 4 {
                eprintln!(
                    "spg-server: v2/v3 WAL truncated at offset {cur} (need 4-byte CRC, have {})",
                    bytes.len() - cur
                );
                cur = frame_off;
                break;
            }
            let crc_arr: [u8; 4] = bytes[cur..cur + 4].try_into().expect("checked");
            cur += 4;
            Some(u32::from_le_bytes(crc_arr))
        } else {
            None
        };
        // v3 carries a 1-byte type tag between the CRC and the
        // payload body. Read it here so the rest of the loop sees
        // a uniform `payload` slice.
        let v3_type_tag = if is_v3 {
            if bytes.len() - cur < 1 {
                eprintln!(
                    "spg-server: v3 WAL truncated at offset {cur} (need 1-byte type, have 0)"
                );
                cur = frame_off;
                break;
            }
            let t = bytes[cur];
            cur += 1;
            Some(t)
        } else {
            None
        };
        if cur + len > bytes.len() {
            // 9.2.0 — a length that runs past the end is a torn tail only
            // if nothing readable follows. A bit flipped in a record's
            // LENGTH field looks exactly like one, and was read as one:
            // recovery dropped every record behind it, cut the file there
            // and came up — measured by
            // `chaos_wal_bit_flip_caught_by_crc32_refuses_to_replay` once
            // the flip landed on a header, where the CRC branch below
            // would have refused. Where the next record starts is unknown
            // (the length was the only pointer), so every later offset is
            // tried; a chain that checks out to the end of the file is
            // records the operator still has.
            if let Some(next) = ((frame_off + 1)..bytes.len()).find(|&p| records_follow(bytes, p)) {
                return Err(std::io::Error::other(format!(
                    "WAL record at offset {frame_off} declares {len} payload bytes, past the end of the log, but readable records follow from offset {next} — this is damage INSIDE the log (a corrupted length), not a torn tail; refusing to replay"
                )));
            }
            eprintln!("spg-server: WAL entry truncated (payload_len={len}) — dropping tail");
            cur = frame_off;
            break;
        }
        let payload = &bytes[cur..cur + len];
        if let Some(expected) = expected_crc {
            let actual = if let Some(tag) = v3_type_tag {
                // CRC covers `[type byte || payload]` in v3 so a
                // flipped type byte fails the check.
                let mut buf = Vec::with_capacity(1 + payload.len());
                buf.push(tag);
                buf.extend_from_slice(payload);
                spg_crypto::crc32::crc32(&buf)
            } else {
                spg_crypto::crc32::crc32(payload)
            };
            if actual != expected {
                // 9.0.4 — a record that does not check out ends recovery,
                // unless readable records follow it.
                //
                // PostgreSQL reads a break in the chain as the end of the
                // usable log and comes up on what preceded it. Refusing
                // instead meant a database that had once run out of disk
                // never started again: the failed append left a
                // half-record, the next one landed behind it, and this
                // check fired on every boot from then on
                // (`xtests/gates/g5-diskfull.sh`, measured on 9.0.3
                // against PostgreSQL 18.6, which survives it).
                //
                // But a bit flipped INSIDE one record leaves every record
                // behind it intact, and those are not the operator's to
                // lose silently — that case still refuses.
                if records_follow(bytes, cur + len) {
                    return Err(std::io::Error::other(format!(
                        "WAL CRC mismatch at offset {frame_off} (expected={expected:#010x}, computed={actual:#010x}, payload_len={len}) — readable records follow it, so this is damage INSIDE the log, not a torn tail; refusing to replay"
                    )));
                }
                //
                // Loud, and it says what it is dropping: this is the
                // one place a WAL byte is ever discarded.
                eprintln!(
                    "spg-server: WAL CRC mismatch at offset {frame_off} \
                     (expected={expected:#010x}, computed={actual:#010x}, payload_len={len}) \
                     — recovery ENDS here; dropping the {} byte(s) from this offset on",
                    bytes.len() - frame_off
                );
                cur = frame_off;
                break;
            }
        }
        // Dispatch by frame version. v1/v2 payload is the SQL text
        // directly; v3 routes on the type tag via `dispatch_v3_record`,
        // which returns `false` only for metadata records (v5.4
        // `durability_checkpoint`) that shouldn't increment the user-
        // SQL `applied` counter.
        let count_as_applied = if let Some(tag) = v3_type_tag {
            dispatch_v3_record(tag, payload, frame_off, engine, state)?
        } else {
            let sql = core::str::from_utf8(payload)
                .map_err(|_| std::io::Error::other("WAL entry has non-UTF-8 SQL"))?;
            // v1/v2 frames predate every prefix record.
            state.apply(engine, sql, frame_off, false)?;
            true
        };
        cur += len;
        if count_as_applied {
            applied += 1;
            if pause_ms > 0 {
                std::thread::sleep(core::time::Duration::from_millis(pause_ms));
            }
        }
    }
    // `cur` is where the readable WAL ends: every break above rewinds it
    // to the start of the record it could not read.
    Ok(WalReplay {
        applied,
        valid_bytes: cur,
    })
}

#[cfg(test)]
mod wal_v3_durability_marker_tests {
    use super::{
        Engine, WAL_V2_SENTINEL, WAL_V3_FLAG, WAL_V3_SENTINEL, WAL_V3_TYPE_AUTO_COMMIT_SQL,
        WAL_V3_TYPE_DURABILITY_CHECKPOINT, encode_durability_marker, encode_wal_v3_record,
        replay_wal_bytes,
    };

    #[test]
    fn durability_marker_frame_shape_pins_v3_wire() {
        // Wire-format pin: a marker for byte_offset=0x1234_5678 must
        // produce the v3 envelope `[sentinel|len=8][crc][type=0x02]
        // [u64 LE offset]` — 17 bytes total. Any future change to
        // the frame layout breaks this test, forcing a STABILITY
        // bump conversation.
        let bytes = encode_durability_marker(0x1234_5678).unwrap();
        assert_eq!(bytes.len(), 17, "marker frame must be 17 bytes");
        let raw_len = u32::from_le_bytes(bytes[0..4].try_into().unwrap());
        let len_field = raw_len & !(WAL_V2_SENTINEL | WAL_V3_FLAG);
        assert_eq!(len_field, 8, "marker payload is 8 bytes (the u64 offset)");
        assert_eq!(
            raw_len & WAL_V3_SENTINEL,
            WAL_V3_SENTINEL,
            "marker must carry v3 sentinel bits",
        );
        assert_eq!(
            bytes[8], WAL_V3_TYPE_DURABILITY_CHECKPOINT,
            "type byte must be 0x02",
        );
        let offset = u64::from_le_bytes(bytes[9..17].try_into().unwrap());
        assert_eq!(offset, 0x1234_5678, "payload echoes the offset arg");
    }

    #[test]
    fn replay_skips_durability_markers_and_does_not_increment_applied() {
        // A WAL containing only durability markers replays as a
        // no-op: applied=0, no engine mutation. Three markers at
        // different "recorded offsets" — none match the actual
        // frame_off in this synthetic stream (the first marker is
        // at byte 0, the others follow), so the consistency check
        // hits stderr but replay keeps going.
        let mut stream = Vec::new();
        stream.extend_from_slice(&encode_durability_marker(0).unwrap());
        stream.extend_from_slice(&encode_durability_marker(17).unwrap());
        stream.extend_from_slice(&encode_durability_marker(34).unwrap());
        let mut engine = Engine::new();
        let applied = replay_wal_bytes(&stream, &mut engine).expect("replay must accept markers");
        assert_eq!(applied, 0, "markers do not count as applied records");
    }

    #[test]
    fn replay_mixes_sql_and_markers_advancing_cursor_correctly() {
        // Marker interleaved between two CREATE TABLE statements
        // must not affect cursor accounting: both CREATE TABLEs
        // apply, marker no-ops, applied=2.
        let mut stream = Vec::new();
        let create_a =
            encode_wal_v3_record(WAL_V3_TYPE_AUTO_COMMIT_SQL, b"CREATE TABLE a (id INT)").unwrap();
        let create_b =
            encode_wal_v3_record(WAL_V3_TYPE_AUTO_COMMIT_SQL, b"CREATE TABLE b (id INT)").unwrap();
        let marker_off = create_a.len() as u64;
        let marker = encode_durability_marker(marker_off).unwrap();
        stream.extend_from_slice(&create_a);
        stream.extend_from_slice(&marker);
        stream.extend_from_slice(&create_b);
        let mut engine = Engine::new();
        let applied =
            replay_wal_bytes(&stream, &mut engine).expect("mixed stream must replay cleanly");
        assert_eq!(
            applied, 2,
            "two CREATE TABLEs applied; marker doesn't count"
        );
    }

    #[test]
    fn replay_rejects_marker_with_wrong_payload_length() {
        // A v3 frame typed 0x02 but carrying a payload != 8 bytes is
        // a structural error — replay must surface it, not silently
        // tolerate it. Forge such a frame via `encode_wal_v3_record`
        // with a 4-byte payload.
        let bad =
            encode_wal_v3_record(WAL_V3_TYPE_DURABILITY_CHECKPOINT, &0u32.to_le_bytes()).unwrap();
        let mut engine = Engine::new();
        let err = replay_wal_bytes(&bad, &mut engine).expect_err("4-byte payload must error");
        let msg = err.to_string();
        assert!(
            msg.contains("durability_checkpoint") && msg.contains("4-byte payload"),
            "error message should name the malformed marker: got {msg:?}",
        );
    }
}

#[cfg(test)]
mod wal_sync_tests {
    /// v7.39 (round 702-SW) — the primitive completes and the file's bytes
    /// survive it. What CANNOT be unit-tested is the barrier semantics —
    /// that lives in the kernel — so what this pins is the seam: the call
    /// succeeds on a real file on the filesystems the tests run on, both
    /// with the default (F_BARRIERFSYNC on macOS) and with the strict
    /// opt-in path's primitive (`sync_data`, exercised directly since the
    /// env override is process-wide and cached).
    fn alloc_fmt_probe_name() -> String {
        format!("probe-{}.wal", std::process::id())
    }

    #[test]
    fn wal_sync_completes_and_preserves_bytes() {
        use std::io::Write as _;
        // Per-process path. A fixed name here made the test fail whenever
        // two runs of this binary overlapped: one truncates the file while
        // the other is reading it back, and the reader reports NotFound on
        // a line that looks like a WAL defect rather than a shared path.
        let dir = std::env::temp_dir().join("spg_wal_sync_test");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(alloc_fmt_probe_name());
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&path)
            .unwrap();
        f.write_all(b"barrier-me").unwrap();
        super::wal_sync(&f).expect("wal_sync must succeed on a plain file");
        f.sync_data().expect("the strict primitive still works too");
        assert_eq!(std::fs::read(&path).unwrap(), b"barrier-me");
        let _ = std::fs::remove_file(&path);
    }
}

#[cfg(test)]
mod wal_mysql_dialect_tests {
    use super::{
        Engine, WAL_COMPRESS_ALGO_NONE, WAL_V3_TYPE_AUTO_COMMIT_SQL, WAL_V3_TYPE_MYSQL_SQL,
        encode_wal_v3_record, replay_wal_bytes,
    };

    fn show_create(e: &mut Engine, table: &str) -> String {
        match e.execute(&format!("SHOW CREATE TABLE {table}")) {
            Ok(spg_engine::QueryResult::Rows { rows, .. }) => {
                spg_engine::eval::value_to_text(&rows[0].values[1])
            }
            other => panic!("{other:?}"),
        }
    }

    const DDL: &str = "CREATE TABLE w (t TINYINT, m MEDIUMINT, ts TIMESTAMP NULL, d DATETIME(3))";

    /// v7.39.2 — recovery replays the SQL TEXT, so the dialect has to
    /// travel with it.
    ///
    /// Measured on 7.39.1: after a restart that replayed the WAL, a
    /// MySQL `TINYINT` column read back `smallint`, `MEDIUMINT` read
    /// `int`, a declared `TIMESTAMP` read `datetime`, and `DATETIME(3)`
    /// had lost its fractional-seconds precision and stored microseconds
    /// again. A `mysqldump` taken after a bounce wrote a different
    /// schema from the one that had been created, and nothing said so.
    #[test]
    fn a_mysql_ddl_replays_in_the_dialect_it_was_written_in() {
        let mut payload = alloc_payload(DDL);
        let frame = encode_wal_v3_record(WAL_V3_TYPE_MYSQL_SQL, &payload).expect("encode");
        payload.clear();
        let mut e = Engine::new();
        replay_wal_bytes(&frame, &mut e).expect("replay");
        let ddl = show_create(&mut e, "w");
        for want in [
            "`t` tinyint",
            "`m` mediumint",
            "`ts` timestamp",
            "`d` datetime(3)",
        ] {
            assert!(ddl.contains(want), "missing {want}:\n{ddl}");
        }
    }

    /// The control that names the mechanism: the SAME text replayed
    /// through the dialect-less frame loses every one of those markers.
    /// That is what 7.39.1 did to a MySQL DDL, and it is still what a
    /// PostgreSQL statement's frame means.
    #[test]
    fn the_dialect_less_frame_is_what_lost_them() {
        let frame =
            encode_wal_v3_record(WAL_V3_TYPE_AUTO_COMMIT_SQL, DDL.as_bytes()).expect("encode");
        let mut e = Engine::new();
        replay_wal_bytes(&frame, &mut e).expect("replay");
        let ddl = show_create(&mut e, "w");
        assert!(!ddl.contains("tinyint"), "{ddl}");
        assert!(!ddl.contains("mediumint"), "{ddl}");
    }

    /// And the dialect does not leak into the frames after it: they are
    /// replayed onto ONE engine.
    #[test]
    fn the_dialect_does_not_leak_past_its_frame() {
        let mut bytes =
            encode_wal_v3_record(WAL_V3_TYPE_MYSQL_SQL, &alloc_payload(DDL)).expect("encode");
        bytes.extend_from_slice(
            &encode_wal_v3_record(WAL_V3_TYPE_AUTO_COMMIT_SQL, b"CREATE TABLE p (a SMALLINT)")
                .expect("encode"),
        );
        let mut e = Engine::new();
        replay_wal_bytes(&bytes, &mut e).expect("replay");
        assert!(!e.in_mysql_dialect(), "the dialect outlived its frame");
    }

    /// v7.39.2 — the WRITE side picks the dialect-carrying frame.
    ///
    /// The two tests above build the frame by hand, so ablating the
    /// CHOICE — `in_mysql_dialect()` at the persist site — left them
    /// green. This pins the encoder that choice reaches for: a MySQL
    /// statement gets type 0x04, a PostgreSQL one keeps 0x01, and a
    /// PG-only deployment's WAL is therefore byte-identical to 7.39.1's.
    #[test]
    fn the_mysql_encoder_writes_its_own_frame_type() {
        let m = crate::observability::Metrics::default();
        let mysql = super::encode_wal_auto_commit_sql_mysql("SELECT 1", &m).expect("encode");
        let pg = super::encode_wal_auto_commit_sql_metrics("SELECT 1", &m).expect("encode");
        // `[u32 len|sentinel][u32 crc][u8 type]…`
        assert_eq!(mysql[8], WAL_V3_TYPE_MYSQL_SQL, "{mysql:?}");
        assert_eq!(pg[8], WAL_V3_TYPE_AUTO_COMMIT_SQL, "{pg:?}");
        // And the MySQL payload carries its algo byte before the SQL.
        assert_eq!(mysql[9], WAL_COMPRESS_ALGO_NONE);
        assert_eq!(&mysql[10..], b"SELECT 1");
    }

    fn alloc_payload(sql: &str) -> Vec<u8> {
        let mut p = Vec::with_capacity(1 + sql.len());
        p.push(WAL_COMPRESS_ALGO_NONE);
        p.extend_from_slice(sql.as_bytes());
        p
    }
}

#[cfg(test)]
mod wal_corrupted_length_tests {
    use super::{
        Engine, WAL_V3_TYPE_AUTO_COMMIT_SQL, encode_wal_v3_record, replay_wal_bytes_reporting,
    };

    fn three_records() -> (Vec<u8>, usize) {
        let mut bytes = Vec::new();
        for sql in [
            "CREATE TABLE t (id INT)",
            "INSERT INTO t VALUES (1)",
            "INSERT INTO t VALUES (2)",
        ] {
            bytes
                .extend(encode_wal_v3_record(WAL_V3_TYPE_AUTO_COMMIT_SQL, sql.as_bytes()).unwrap());
        }
        let first = encode_wal_v3_record(WAL_V3_TYPE_AUTO_COMMIT_SQL, b"CREATE TABLE t (id INT)")
            .unwrap()
            .len();
        (bytes, first)
    }

    /// A bit flipped in a record's LENGTH, with records behind it, is damage
    /// inside the log: recovery refuses, as it does for a flipped payload.
    #[test]
    fn a_corrupted_length_with_records_behind_it_refuses() {
        let (mut bytes, second) = three_records();
        bytes[second + 2] ^= 0x01; // bit 16 of the second record's length
        let mut e = Engine::new();
        let Err(err) = replay_wal_bytes_reporting(&bytes, &mut e) else {
            panic!("a corrupted length with records behind it must refuse");
        };
        assert!(err.to_string().contains("corrupted length"), "{err}");
    }

    /// A record cut short at the end is a torn tail: recovery keeps what
    /// precedes it and reports where the readable log ends.
    #[test]
    fn a_record_cut_short_at_the_end_is_a_torn_tail() {
        let (bytes, _) = three_records();
        let cut = bytes.len() - 3;
        let mut e = Engine::new();
        let replay = replay_wal_bytes_reporting(&bytes[..cut], &mut e).expect("torn tail replays");
        assert_eq!(replay.applied, 2);
        assert!(replay.valid_bytes < cut);
    }
}

/// One record read off the front of a buffer of WAL bytes.
pub(crate) struct RawRecord<'a> {
    /// Bytes the record occupies, header included.
    pub(crate) len: usize,
    /// The v3 type tag; `None` for a v1/v2 record, whose payload is SQL.
    pub(crate) tag: Option<u8>,
    pub(crate) payload: &'a [u8],
}

/// The record at the front of `buf`, or `None` while `buf` does not hold
/// all of it yet. A record that fails its CRC is an error.
pub(crate) fn next_record(buf: &[u8]) -> std::io::Result<Option<RawRecord<'_>>> {
    let Some(head) = buf.get(..4) else {
        return Ok(None);
    };
    let raw_len = u32::from_le_bytes(head.try_into().expect("four bytes"));
    let is_v2 = raw_len & WAL_V2_SENTINEL != 0;
    let is_v3 = is_v2 && (raw_len & WAL_V3_FLAG != 0);
    let len_mask = if is_v3 {
        !(WAL_V2_SENTINEL | WAL_V3_FLAG)
    } else {
        !WAL_V2_SENTINEL
    };
    let body = (raw_len & len_mask) as usize;
    let header = if is_v3 {
        9
    } else if is_v2 {
        8
    } else {
        4
    };
    let Some(payload) = buf.get(header..header + body) else {
        return Ok(None);
    };
    let tag = is_v3.then(|| buf[8]);
    if is_v2 {
        let expected = u32::from_le_bytes(buf[4..8].try_into().expect("four bytes"));
        let actual = match tag {
            Some(t) => {
                let mut b = Vec::with_capacity(1 + payload.len());
                b.push(t);
                b.extend_from_slice(payload);
                spg_crypto::crc32::crc32(&b)
            }
            None => spg_crypto::crc32::crc32(payload),
        };
        if actual != expected {
            return Err(std::io::Error::other(format!(
                "WAL record CRC mismatch (expected={expected:#010x}, computed={actual:#010x}, payload_len={body})"
            )));
        }
    }
    Ok(Some(RawRecord {
        len: header + body,
        tag,
        payload,
    }))
}
