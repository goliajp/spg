//! What a statement drew on besides its SQL, and the bytes a host that
//! logs statements as text writes in front of each one so that a replay
//! draws on the same: the server and the embedded engine write the same
//! payload.

use alloc::vec::Vec;

/// 9.2.0 — what a statement drew on besides its SQL: the instant it
/// started, the random state it started from, and the last `uuidv7` its
/// backend had minted. A host that logs statements as text records these
/// with each one and hands them back on replay
/// ([`crate::Engine::replay_statement`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatementInputs {
    /// Microseconds since the Unix epoch.
    pub at: i64,
    /// The session PRNG's state.
    pub random: u64,
    /// The backend's last `uuidv7` time field, packed.
    pub uuid_floor: u64,
}

impl StatementInputs {
    /// The logged form: 24 bytes (the instant, the random state, the
    /// `uuidv7` floor), then 8 for each reading of the wall clock the
    /// statement took (`clock_timestamp()`).
    #[must_use]
    pub fn encode(self, wall: &[i64]) -> Vec<u8> {
        let mut payload = Vec::with_capacity(24 + 8 * wall.len());
        payload.extend_from_slice(&self.at.to_le_bytes());
        payload.extend_from_slice(&self.random.to_le_bytes());
        payload.extend_from_slice(&self.uuid_floor.to_le_bytes());
        for r in wall {
            payload.extend_from_slice(&r.to_le_bytes());
        }
        payload
    }

    /// [`Self::encode`]'s bytes read back, with the wall-clock readings.
    /// Bytes written before 9.2.0 carry the first two words (16 bytes)
    /// and read back with a floor of 0. `None` for any other length.
    #[must_use]
    pub fn decode(payload: &[u8]) -> Option<(Self, Vec<i64>)> {
        if payload.len() != 16 && (payload.len() < 24 || payload.len() % 8 != 0) {
            return None;
        }
        let word = |at: usize| <[u8; 8]>::try_from(&payload[at..at + 8]).expect("length checked");
        let inputs = Self {
            at: i64::from_le_bytes(word(0)),
            random: u64::from_le_bytes(word(8)),
            uuid_floor: if payload.len() >= 24 {
                u64::from_le_bytes(word(16))
            } else {
                0
            },
        };
        let wall = (24..payload.len())
            .step_by(8)
            .map(|at| i64::from_le_bytes(word(at)))
            .collect();
        Some((inputs, wall))
    }

    /// The running statement's inputs and wall-clock readings, logged
    /// form; `None` when no statement is running or no clock is installed.
    #[must_use]
    pub fn recorded() -> Option<Vec<u8>> {
        Some(crate::statement_volatiles()?.encode(&crate::statement_wall_readings()))
    }
}

/// The next of the statements a host runs under one
/// [`super::StatementClock`] (a COPY's rows) begins: at the command's
/// instant, on readings of its own, since each is logged and replayed by
/// itself. Readings being replayed stay.
pub(crate) fn renew() {
    if super::load_stmt_start() == super::UNSET {
        return;
    }
    super::reset_statement_seq();
    super::set_stmt_uuid_floor(super::uuid_floor());
    super::store_stmt_random(crate::eval::math::random_state());
    super::wall_readings::renew();
    crate::session_reads::renew();
}
