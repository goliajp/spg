//! 9.2.0 — an autocommit write logged as the rows it left, each named by
//! its table's key (`spg_storage::keyed_redo`, the payload the server logs
//! too), never by position or row id: positions move under vacuum, a
//! cold-tier row has none, and a snapshot's ids need not be the ones the
//! writer saw. A write the engine cannot say that way (an update or delete
//! in a table without a primary key or a NOT NULL unique key, a sequence, a
//! trigger, DDL) is logged as its statement.
//!
//! Replay applies a record's rows as one transaction and refuses a change
//! whose row is not there: the log and the data have parted, and going on
//! would commit a database the log never described.

use spg_engine::Engine;
use spg_storage::keyed_redo::{TableChanges, decode_keyed_changes, encode_keyed_changes};

use crate::encode_v6_framed;

pub(crate) const RECORD: u8 = 0x16;

/// The record for `tables`, written at `commit_lsn`.
pub(crate) fn encode(
    tables: &[TableChanges],
    prev_lsn: u64,
    commit_lsn: u64,
    commit_unix_us: i64,
) -> Vec<u8> {
    encode_v6_framed(
        RECORD,
        &encode_keyed_changes(tables),
        prev_lsn,
        commit_lsn,
        commit_unix_us,
    )
}

/// Apply the record at offset `at` whose payload is `payload`.
pub(crate) fn apply(engine: &mut Engine, payload: &[u8], at: usize) -> Result<(), String> {
    let tables = decode_keyed_changes(payload)
        .map_err(|e| format!("row changes decode at offset {at}: {e:?}"))?;
    engine
        .replay_row_changes(None, &tables)
        .map_err(|e| format!("row changes at offset {at} refused: {e}"))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use spg_engine::Engine;

    use crate::{WAL_V5_TYPE_ROW_REDO, encode_v6_framed, replay};

    fn scratch(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join("spg-tests").join(format!(
            "spg-row-changes-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn ids(engine: &mut Engine) -> String {
        format!(
            "{:?}",
            engine.execute("SELECT id FROM t ORDER BY id").unwrap()
        )
    }

    // a log an older release wrote holds position-addressed row records;
    // they still replay
    #[test]
    fn an_older_releases_row_redo_record_still_replays() {
        let create = "CREATE TABLE t (id INT)";
        let mut writer = Engine::new();
        writer.execute(create).unwrap();
        writer.set_redo_capture(true);
        writer.execute("INSERT INTO t VALUES (1), (2)").unwrap();
        let redo = writer.take_redo();
        assert!(!redo.is_empty(), "the writer captured no rows");
        let record = encode_v6_framed(
            WAL_V5_TYPE_ROW_REDO,
            &spg_storage::encode_redo_log(&redo),
            0,
            1,
            0,
        );
        let dir = scratch("v5");
        let chunk = dir.join("0000000000000000_0000000000000001.wal");
        std::fs::write(&chunk, record).unwrap();
        let mut reader = Engine::new();
        reader.execute(create).unwrap();
        let replayed =
            replay::replay_chunks(&[chunk], &mut reader, &|_, _| true, &|f| Ok(f)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(replayed.applied, 1);
        assert_eq!(ids(&mut reader), ids(&mut writer));
    }
}
