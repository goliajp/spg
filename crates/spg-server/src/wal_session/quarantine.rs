//! Recovery's quarantine: a record the engine refuses is skipped, the
//! start goes on, and the record is said on stderr and noted in the
//! engine, where `spg_wal_quarantine` lists it.

use spg_engine::{Engine, EngineError};

use super::ReplayState;

/// The WAL file being replayed, and where in it the replayed bytes start:
/// recovery skips what a checkpoint already holds, so an offset into the
/// bytes it reads is not an offset into the file.
#[derive(Debug, Default)]
pub(crate) struct Origin {
    pub(crate) file: Option<String>,
    pub(crate) base: usize,
}

impl Origin {
    /// The origin of records nested in the payload of the v3 frame at
    /// `frame_off`, starting `at` bytes into that payload (past the frame's
    /// 9-byte header): their offsets then name their own place in the file.
    pub(crate) fn nested(&self, frame_off: usize, at: usize) -> Self {
        Self {
            file: self.file.clone(),
            base: self.base + frame_off + 9 + at,
        }
    }
}

impl ReplayState {
    /// Skip one statement the engine refused.
    pub(super) fn quarantine_statement(
        &self,
        engine: &Engine,
        sql: &str,
        frame_off: usize,
        e: &EngineError,
    ) {
        let at = self.origin.base + frame_off;
        eprintln!(
            "spg-server: WAL replay QUARANTINED statement at offset {at} \
             (boot continues): {sql:?} rejected: {e:?}"
        );
        engine.note_quarantined_statement(
            self.origin.file.as_deref(),
            at as u64,
            sql,
            &e.to_string(),
        );
    }

    /// Skip a transaction whose rows did not apply; the caller rolls it back.
    pub(super) fn quarantine_rows(&self, engine: &Engine, frame_off: usize, e: &EngineError) {
        let at = self.origin.base + frame_off;
        eprintln!(
            "spg-server: WAL replay QUARANTINED a transaction's rows at offset \
             {at} (boot continues; the transaction is rolled back): {e:?}"
        );
        engine.note_quarantined_transaction(self.origin.file.as_deref(), at as u64, &e.to_string());
    }
}
