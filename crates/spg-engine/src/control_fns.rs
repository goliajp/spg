//! `pg_control_system`, `pg_control_checkpoint`, `pg_control_init` and
//! `pg_control_recovery`: what PostgreSQL keeps in a cluster's control file,
//! answered from what SPG keeps. The host knows the cluster's identity and
//! its last checkpoint; the engine knows its counters and settings; the
//! constants are the ones `SHOW` reports. A primary has no recovery or
//! backup in progress.

use alloc::vec::Vec;

use spg_storage::{ColumnSchema, DataType, Row, Value};

use crate::Engine;

/// The PostgreSQL 18 control-file and catalog versions SPG answers as.
const PG_CONTROL_VERSION: i32 = 1800;
const CATALOG_VERSION_NO: i32 = 202_506_291;
/// With no host there is no process to have started; a fixed instant.
const NO_HOST_START_US: i64 = 1_577_836_800_000_000;

pub(crate) fn columns(name: &str) -> Option<Vec<ColumnSchema>> {
    use DataType::{BigInt, Bool, Int, Oid, PgLsn, Text, Timestamptz, Xid};
    let cols: &[(&str, DataType)] = match name {
        "pg_control_system" => &[
            ("pg_control_version", Int),
            ("catalog_version_no", Int),
            ("system_identifier", BigInt),
            ("pg_control_last_modified", Timestamptz),
        ],
        "pg_control_checkpoint" => &[
            ("checkpoint_lsn", PgLsn),
            ("redo_lsn", PgLsn),
            ("redo_wal_file", Text),
            ("timeline_id", Int),
            ("prev_timeline_id", Int),
            ("full_page_writes", Bool),
            ("next_xid", Text),
            ("next_oid", Oid),
            ("next_multixact_id", Xid),
            ("next_multi_offset", Xid),
            ("oldest_xid", Xid),
            ("oldest_xid_dbid", Oid),
            ("oldest_active_xid", Xid),
            ("oldest_multi_xid", Xid),
            ("oldest_multi_dbid", Oid),
            ("oldest_commit_ts_xid", Xid),
            ("newest_commit_ts_xid", Xid),
            ("checkpoint_time", Timestamptz),
        ],
        "pg_control_init" => &[
            ("max_data_alignment", Int),
            ("database_block_size", Int),
            ("blocks_per_segment", Int),
            ("wal_block_size", Int),
            ("bytes_per_wal_segment", Int),
            ("max_identifier_length", Int),
            ("max_index_columns", Int),
            ("max_toast_chunk_size", Int),
            ("large_object_chunk_size", Int),
            ("float8_pass_by_value", Bool),
            ("data_page_checksum_version", Int),
            ("default_char_signedness", Bool),
        ],
        "pg_control_recovery" => &[
            ("min_recovery_end_lsn", PgLsn),
            ("min_recovery_end_timeline", Int),
            ("backup_start_lsn", PgLsn),
            ("backup_end_lsn", PgLsn),
            ("end_of_backup_record_required", Bool),
        ],
        _ => return None,
    };
    let col = |&(n, ty): &(&str, DataType)| ColumnSchema::new(n, ty, true);
    Some(cols.iter().map(col).collect())
}

/// When the server started, in microseconds since the Unix epoch.
pub(crate) fn started_at() -> i64 {
    crate::host::control().map_or(NO_HOST_START_US, |f| f.started_at_us)
}

impl Engine {
    /// The OID the next object will be given and the next transaction id,
    /// which a host records as it writes a checkpoint.
    #[must_use]
    pub fn control_counters(&self) -> (u32, u64) {
        (
            self.active_catalog().next_oid(),
            spg_storage::row_header::current_version(),
        )
    }

    /// Record a checkpoint of this database written at `at_us`
    /// (microseconds since the Unix epoch), with the counters as they
    /// stand now. Every handle of the database reports it in
    /// `pg_control_checkpoint()` and `pg_control_system()`, in place of
    /// the host's.
    pub fn note_checkpoint(&self, at_us: i64) {
        *self.shared.last_checkpoint.lock() = Some((at_us, self.control_counters()));
    }

    /// The one row of `pg_control_*` `name`.
    pub(crate) fn control_row(&self, name: &str) -> Row<'static> {
        let mut facts = crate::host::control().unwrap_or_default();
        if let Some((at, (oid, xid))) = *self.shared.last_checkpoint.lock() {
            facts.checkpoint_time_us = at;
            facts.next_oid = oid;
            facts.next_xid = xid;
        }
        // a control file keeps whole seconds
        let checkpoint_time = match facts.checkpoint_time_us {
            0 => started_at(),
            t => t,
        }
        .div_euclid(1_000_000)
            * 1_000_000;
        let lsn = facts.checkpoint_lsn;
        let (next_oid, next_xid) = match (facts.next_oid, facts.next_xid) {
            (0, _) | (_, 0) => self.control_counters(),
            recorded => recorded,
        };
        // every database shares the datadir's frozen xid; PG names the first
        let db = crate::system_catalog::databases(self)
            .iter()
            .map(|d| d.0)
            .min()
            .unwrap_or(1);
        let first_normal_xid = u32::try_from(spg_storage::row_header::XMIN_FROZEN + 2).unwrap_or(3);
        let values = match name {
            "pg_control_system" => alloc::vec![
                Value::Int(PG_CONTROL_VERSION),
                Value::Int(CATALOG_VERSION_NO),
                Value::BigInt(
                    i64::try_from(facts.system_identifier & (i64::MAX as u64)).unwrap_or(0)
                ),
                Value::Timestamp(checkpoint_time),
            ],
            "pg_control_checkpoint" => alloc::vec![
                Value::PgLsn(lsn),
                Value::PgLsn(lsn),
                Value::text(crate::wal_names::file_name(lsn)),
                Value::Int(1),
                Value::Int(1),
                Value::Bool(self.full_page_writes()),
                Value::text(alloc::format!("0:{next_xid}")),
                Value::BigInt(i64::from(next_oid)),
                Value::Xid(1),
                Value::Xid(0),
                Value::Xid(first_normal_xid),
                Value::BigInt(db),
                Value::Xid(0),
                Value::Xid(1),
                Value::BigInt(db),
                Value::Xid(0),
                Value::Xid(0),
                Value::Timestamp(checkpoint_time),
            ],
            "pg_control_init" => alloc::vec![
                Value::Int(8),
                Value::Int(8192),
                Value::Int(131_072),
                Value::Int(8192),
                Value::Int(16_777_216),
                Value::Int(64),
                Value::Int(32),
                Value::Int(1996),
                Value::Int(2048),
                Value::Bool(true),
                // SPG writes no page checksums (`SHOW data_checksums` is off)
                Value::Int(0),
                Value::Bool(true),
            ],
            _ => alloc::vec![
                Value::PgLsn(0),
                Value::Int(0),
                Value::PgLsn(0),
                Value::PgLsn(0),
                Value::Bool(false),
            ],
        };
        Row::new(values)
    }

    fn full_page_writes(&self) -> bool {
        let set = self.sess().session_params.get("full_page_writes").cloned();
        let value =
            set.or_else(|| crate::guc_catalog::guc_boot_value("full_page_writes").map(Into::into));
        value.is_none_or(|v| matches!(v.to_ascii_lowercase().as_str(), "on" | "true" | "1" | "yes"))
    }
}
