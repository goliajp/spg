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
    /// The followed primary's sessions, and the ids they have here.
    pub(crate) fn mapped(&self) -> &std::collections::BTreeMap<u32, u32> {
        &self.mapped
    }

    /// The sessions of this server's own log that have not ended.
    pub(crate) fn open_sessions(&self) -> impl Iterator<Item = u32> {
        self.sessions.iter().copied()
    }

    /// Nothing is held for the next statement.
    pub(crate) fn between_statements(&self) -> bool {
        self.prefix.is_none()
            && self.volatiles.is_none()
            && self.wall.is_empty()
            && self.session_reads.is_empty()
            && self.commit_limit.is_none()
    }

    /// The statement the last records belong to does not come, or comes
    /// with those records again.
    pub(crate) fn forget_prefix(&mut self) {
        (self.prefix, self.volatiles, self.commit_limit) = (None, None, None);
        self.wall.clear();
        self.session_reads.clear();
    }

    /// Where the log to go on with ends, when its last whole record ends at
    /// `cur` and its last whole statement at `whole`: a torn write can end
    /// it between a statement and the records in front that say how it ran.
    pub(crate) fn end_whole(&mut self, whole: usize, cur: usize) -> usize {
        if whole < cur {
            let base = self.origin.base;
            eprintln!(
                "spg-server: the log ends in front of a statement, at offset {}; \
                 reading it up to offset {}",
                base + cur,
                base + whole
            );
            self.forget_prefix();
        }
        whole
    }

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wal::{encode_commit_limit, encode_wal_record, encode_wal_volatile_inputs};
    use crate::wal_session::{apply_records, encode_session_prefix};

    /// A statement passed over takes with it what was said about it.
    #[test]
    fn a_quarantined_transaction_leaves_nothing_for_the_next_statement() {
        let inputs = spg_engine::StatementInputs::decode(&[0; 24]).unwrap().0;
        let mut state = ReplayState::default();
        state.quarantined.insert(7);
        let records = [
            encode_session_prefix(7, true).unwrap(),
            encode_wal_volatile_inputs(Some(inputs), &[1]).unwrap(),
            encode_commit_limit(1, &[]).unwrap(),
            encode_wal_record("INSERT INTO a VALUES (1)").unwrap(),
        ];
        apply_records(&records.concat(), &mut Engine::new(), &mut state).unwrap();
        assert!(state.between_statements());
    }
}
