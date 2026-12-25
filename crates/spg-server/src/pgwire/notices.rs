//! NoticeResponse messages: what a statement raised, ahead of its reply.

use std::io::Write;

use super::{ServerState, script, send_fields};

/// v7.39 (read01 round 46) — drain the NOTICEs the statement just executed
/// raised and send one NoticeResponse each, ahead of the row / command reply
/// (PG's order). Called on every simple-query path, unconditionally, so a
/// failed statement can't leak its notices into the next one.
pub(super) fn drain_notices(state: &ServerState, wbuf: &mut Vec<u8>) -> std::io::Result<()> {
    // v7.39 (round 621) — `client_min_messages` decides which of these the
    // client is told about. It used to decide nothing: the GUC was validated
    // on the way in and never read, so `SET client_min_messages = warning`
    // left every `DROP … IF EXISTS` notice coming.
    let (notices, warning_reaches) = match crate::handles::local(state) {
        Ok(mut e) => {
            let kept: Vec<_> = e
                .take_notices()
                .into_iter()
                .filter(|n| e.notice_severity_reaches_client(n.severity))
                .collect();
            (
                kept,
                e.notice_severity_reaches_client(spg_engine::NoticeSeverity::Warning),
            )
        }
        Err(_) => return Ok(()),
    };
    for n in &notices {
        send_notice(wbuf, n.severity, &n.message, n.position)?;
    }
    // v7.39 (round 318, V51) — diagnostics raised by the host side of a
    // builtin (pg_cancel_backend / pg_terminate_backend naming an id that
    // is not a live connection). The engine has no registry, so the
    // warning is produced where the fact is known and drained here.
    for w in crate::take_host_warnings() {
        if warning_reaches {
            send_notice(wbuf, spg_engine::NoticeSeverity::Warning, &w, None)?;
        }
    }
    Ok(())
}

/// What computing the next row raised goes ahead of it, as on PG.
pub(super) fn send_row_notices(
    stream: &mut dyn Write,
    notices: &spg_engine::eval_notices::EvalNotices,
) -> Result<(), spg_engine::EngineError> {
    for n in notices.take() {
        send_notice(stream, n.severity, &n.message, n.position)
            .map_err(|e| spg_engine::EngineError::Unsupported(e.to_string()))?;
    }
    Ok(())
}

/// NoticeResponse ('N'): an ErrorResponse's fields with the engine's
/// severity and the notice's SQLSTATE, as PG sends a notice or a warning.
pub(super) fn send_notice(
    stream: &mut dyn Write,
    severity: spg_engine::NoticeSeverity,
    msg: &str,
    position: Option<usize>,
) -> std::io::Result<()> {
    let (main, ..) = spg_engine::sqlstate::split_detail_and_hint(msg);
    let (main, _) = spg_engine::error_fields::take_named(main);
    let code = spg_engine::sqlstate::notice_sqlstate(severity, main);
    send_as(stream, severity, code, msg, position)
}

/// [`send_notice`] with a SQLSTATE of the caller's.
pub(super) fn send_as(
    stream: &mut dyn Write,
    severity: spg_engine::NoticeSeverity,
    code: &str,
    msg: &str,
    position: Option<usize>,
) -> std::io::Result<()> {
    let mut body = Vec::new();
    body.push(b'S');
    body.extend_from_slice(severity.as_pg_str().as_bytes());
    body.push(0);
    body.push(b'V');
    body.extend_from_slice(severity.as_pg_str().as_bytes());
    body.push(0);
    // a DETAIL / HINT goes in its own field, as on an error
    let (main, detail, hint) = spg_engine::sqlstate::split_detail_and_hint(msg);
    // the engine's own position, counted from the start of the whole simple-query message
    let position = position.and_then(script::in_message).map(|p| p.to_string());
    let (main, named) = spg_engine::error_fields::take_named(main);
    body.push(b'C');
    body.extend_from_slice(code.as_bytes());
    body.push(0);
    for (code, text) in [
        (b'M', Some(main)),
        (b'D', detail),
        (b'H', hint),
        (b'P', position.as_deref()),
    ] {
        if let Some(text) = text {
            body.push(code);
            body.extend_from_slice(text.as_bytes());
            body.push(0);
        }
    }
    send_fields(&mut body, &named);
    body.push(0);
    stream.write_all(b"N")?;
    stream.write_all(
        &u32::try_from(body.len() + 4)
            .unwrap_or(u32::MAX)
            .to_be_bytes(),
    )?;
    stream.write_all(&body)
}
