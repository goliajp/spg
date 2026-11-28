//! The rows a statement's rules' SELECTs returned, each sent as a result
//! of its own ahead of the statement's, as PostgreSQL does in the simple
//! query protocol; the extended protocol sends none.

use super::{encode_data_row, enum_oids, send_command_complete_select_count, send_row_description};
use crate::ServerState;

pub(super) fn send(
    state: &ServerState,
    wbuf: &mut Vec<u8>,
    tx_id: spg_engine::TxId,
) -> std::io::Result<()> {
    let Ok(mut e) = crate::handles::local(state) else {
        return Ok(());
    };
    let sets = e.take_rule_rows();
    let (style, tz) = (e.render_style(), e.session_tz());
    drop(e);
    for (columns, rows) in sets {
        send_row_description(wbuf, &columns, &enum_oids(state, tx_id, &columns))?;
        let arena = bumpalo::Bump::new();
        for row in &rows {
            encode_data_row(wbuf, &columns, row, &arena, &style, &tz)?;
        }
        send_command_complete_select_count(wbuf, rows.len())?;
    }
    Ok(())
}
