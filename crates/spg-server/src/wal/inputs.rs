//! The record in front of a logged statement saying what it drew on
//! besides its text: the instant, the random state, the backend's
//! `uuidv7` floor, and every reading of the wall clock it took.

use super::{WAL_V3_TYPE_VOLATILE_INPUTS, encode_wal_v3_record};

/// 9.0.4 — the record that precedes a statement's own, carrying what
/// the statement drew from. `None` (no statement running, or no clock
/// installed) writes nothing: the SQL record then replays as it always
/// did.
/// 9.2.0 — 24 bytes: the instant, the random state and the backend's
/// `uuidv7` floor (`spg_engine::StatementInputs`), then 8 for each reading
/// of the wall clock the statement took (`clock_timestamp()`). Records
/// written before 9.2.0 carry the first two (16 bytes) and read back with
/// a floor of 0.
pub(crate) fn encode_wal_volatile_inputs(
    volatiles: Option<spg_engine::StatementInputs>,
    wall: &[i64],
) -> std::io::Result<Vec<u8>> {
    let Some(v) = volatiles else {
        return Ok(Vec::new());
    };
    encode_wal_v3_record(WAL_V3_TYPE_VOLATILE_INPUTS, &v.encode(wall))
}

/// A volatile-inputs record read back: what the statement after it ran
/// under, and its wall-clock readings.
pub(super) fn decode(
    payload: &[u8],
    frame_off: usize,
) -> std::io::Result<(Option<spg_engine::StatementInputs>, Vec<i64>)> {
    let (inputs, wall) = spg_engine::StatementInputs::decode(payload).ok_or_else(|| {
        std::io::Error::other(format!(
            "WAL volatile_inputs at offset {frame_off} has {}-byte payload \
             (expected 16, or 24 and 8 per clock reading)",
            payload.len()
        ))
    })?;
    Ok((Some(inputs), wall))
}

/// In front of a statement that read its session's user variables,
/// `LAST_INSERT_ID()`, `ROW_COUNT()` or `CONNECTION_ID()`: what it read.
/// A session is described again after a checkpoint without them, and a
/// replayed read of `@v` answered NULL.
pub(crate) const WAL_V3_TYPE_SESSION_READS: u8 = 0x13;

/// The record for the statement this thread is running; empty when it
/// read nothing of its session.
pub(crate) fn encode_session_reads() -> std::io::Result<Vec<u8>> {
    spg_engine::statement_session_reads().map_or_else(
        || Ok(Vec::new()),
        |read| encode_wal_v3_record(WAL_V3_TYPE_SESSION_READS, &read),
    )
}

/// 9.2.0 — in front of a DO or CALL that failed after a COMMIT in its body:
/// the COMMIT it kept its work to, which a recovery stops it at (a `u32`),
/// then the counters it drew past it (`Engine::routine_commits_kept`).
pub(crate) const WAL_V3_TYPE_COMMIT_LIMIT: u8 = 0x0F;

pub(crate) fn encode_commit_limit(k: u32, counters: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut payload = k.to_le_bytes().to_vec();
    payload.extend_from_slice(counters);
    encode_wal_v3_record(WAL_V3_TYPE_COMMIT_LIMIT, &payload)
}

pub(super) fn decode_commit_limit(
    payload: &[u8],
    frame_off: usize,
) -> std::io::Result<(u32, Vec<u8>)> {
    let (k, counters) = payload.split_at_checked(4).ok_or_else(|| {
        std::io::Error::other(format!(
            "WAL commit_limit at offset {frame_off} has {}-byte payload (expected at least 4)",
            payload.len()
        ))
    })?;
    Ok((
        u32::from_le_bytes(k.try_into().expect("four bytes")),
        counters.to_vec(),
    ))
}

/// 9.2.0 — where the committed sequences stood when a statement that drew
/// from them failed (`Engine::committed_counters`), on its own: the failed
/// statement is not logged, and without this a recovery hands its values
/// out again and numbers every later row lower than it was numbered.
pub(crate) const WAL_V3_TYPE_COUNTERS: u8 = 0x10;

/// Log where the sequences stand after a failed statement that `moved`
/// them (`Engine::take_counters_moved`, taken after every statement),
/// under the engine lock it failed under, so the log keeps the order the
/// values were handed out in.
pub(crate) fn log_failed_counters(
    state: &crate::ServerState,
    engine: &spg_engine::Engine,
    moved: bool,
) -> std::io::Result<()> {
    if !moved || state.wal.is_none() {
        return Ok(());
    }
    let record = encode_wal_v3_record(WAL_V3_TYPE_COUNTERS, &engine.committed_counters())?;
    super::write_wal_group(state, &[record]).map(drop)
}
