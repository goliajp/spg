//! The packet that completes a statement's answer.

use super::write_packet;
use crate::StatementScope;

impl StatementScope<'_> {
    /// Send it with the statement already ended: a client that has read the whole answer and asks
    /// `SHOW PROCESSLIST` on another connection finds this one in `Sleep`. While rows are still
    /// going out the statement is listed as running.
    pub(super) fn reply(
        &self,
        stream: &mut dyn std::io::Write,
        seqno: u8,
        payload: &[u8],
    ) -> std::io::Result<()> {
        self.finish();
        write_packet(stream, seqno, payload)
    }
}
