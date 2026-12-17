use spg_engine::{Engine, EngineError, QueryResult};

use super::{encode_err_packet, encode_lenenc_string, encode_ok_with_affected, mysql_error_parts};

const SERVER_STATUS_DB_DROPPED: u16 = 0x0100;

pub(super) struct StatementDiagnostics {
    pub(super) warnings: u16,
    info: Option<String>,
    ok_status_flags: u16,
    /// The character set the session asked its results in.
    pub(super) results: String,
}

impl StatementDiagnostics {
    pub(super) fn capture(engine: &Engine, result: &Result<QueryResult, EngineError>) -> Self {
        let warnings = u16::try_from(engine.mysql_statement_warning_count()).unwrap_or(u16::MAX);
        let info = match result {
            Ok(QueryResult::CommandOk { .. }) => engine.mysql_statement_info(),
            _ => None,
        };
        let ok_status_flags = if engine.mysql_statement_is_drop_database() {
            SERVER_STATUS_DB_DROPPED
        } else {
            0
        };
        Self {
            warnings,
            info,
            ok_status_flags,
            results: (engine.session_param("character_set_results"))
                .unwrap_or("utf8mb4")
                .to_ascii_lowercase(),
        }
    }

    pub(super) fn encode_ok(&self, affected: u64, insert_id: u64, status: u16) -> Vec<u8> {
        let mut packet = encode_ok_with_affected(
            affected,
            insert_id,
            status | self.ok_status_flags,
            self.warnings,
        );
        if let Some(info) = &self.info {
            encode_lenenc_string(&mut packet, info.as_bytes());
        }
        packet
    }
}

/// The error packet of a failed statement, whose error joins the warnings
/// it gave before it.
pub(super) fn failed(state: &crate::ServerState, e: &EngineError, sql: &str) -> Vec<u8> {
    let mut engine = crate::handles::local(state).expect("engine");
    // the session's database has one home, where `USE` writes it too
    let db = engine.session_param("spg.database").unwrap_or("spg");
    let (errno, sqlstate, msg) = mysql_error_parts(e, db, sql);
    engine.mysql_list_error(errno, &msg);
    encode_err_packet(errno, sqlstate, &msg)
}

/// One clock reading for the statement about to run, its log record
/// included, so a recovery runs it at that instant.
pub(super) fn statement_clock(state: &crate::ServerState) -> Option<impl Sized + use<>> {
    crate::handles::local(state)
        .ok()
        .map(|e| e.begin_statement())
}
