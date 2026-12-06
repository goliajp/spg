use spg_engine::{Engine, EngineError, QueryResult};

use super::{encode_lenenc_string, encode_ok_with_affected};

const SERVER_STATUS_DB_DROPPED: u16 = 0x0100;

pub(super) struct StatementDiagnostics {
    pub(super) warnings: u16,
    info: Option<String>,
    ok_status_flags: u16,
}

impl StatementDiagnostics {
    pub(super) fn capture(engine: &Engine, result: &Result<QueryResult, EngineError>) -> Self {
        let warnings = u16::try_from(engine.mysql_statement_warning_count()).unwrap_or(u16::MAX);
        let info = match result {
            Ok(QueryResult::CommandOk { affected, .. }) => engine.mysql_statement_info(*affected),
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
