//! The settings a new session starts with: the server's `-c`, what
//! `ALTER DATABASE / ROLE ... SET` recorded, and what the startup packet
//! asked for. Applied once the login is verified, by that login's rights.

use std::io::Write;

use spg_engine::NoticeSeverity::Warning;

use super::{ServerState, engine_error_to_wire, notices, send_fatal};

/// The settings the startup packet names: its own keys but for the four the
/// protocol reserves, then those of `options`.
fn requested(params: &[(String, String)]) -> Vec<(String, String)> {
    let mut settings: Vec<(String, String)> = params
        .iter()
        .filter(|(k, _)| {
            !matches!(
                k.as_str(),
                "user" | "database" | "replication" | "options" | "client_encoding_is_reserved"
            )
        })
        .cloned()
        .collect();
    if let Some((_, opts)) = params.iter().find(|(k, _)| k == "options") {
        settings.extend(parse_startup_options(opts));
    }
    settings
}

/// Apply them, lowest first in PostgreSQL's order. A stored default that
/// cannot be applied is a WARNING. A setting the client asked for and may not
/// have, or cannot, ends the connection with SET's own SQLSTATE and message:
/// `false`, the client told.
pub(super) fn apply(
    stream: &mut dyn Write,
    state: &ServerState,
    conn: &crate::ConnState,
    params: &[(String, String)],
) -> std::io::Result<bool> {
    let database = conn.database.read().map(|d| d.clone()).unwrap_or_default();
    // only session state, so next to readers
    let (left_out, refused) = {
        let mut e = crate::handles::read(state)
            .map_err(|_| std::io::Error::other("engine rwlock poisoned"))?;
        e.set_current_session(conn.pid);
        let left_out = e.apply_defaults(&state.boot_gucs, &database, &conn.user);
        // as data, never pasted into a SET: asyncpg's client_encoding
        // arrives as `'utf-8'`, quotes included
        let refused = e.apply_startup_settings(&requested(params)).err();
        let told = e.notice_severity_reaches_client(Warning);
        (left_out.into_iter().filter(move |_| told), refused)
    };
    if let Some(err) = refused {
        let (code, msg) = engine_error_to_wire(&err);
        send_fatal(stream, &code, &msg)?;
        return Ok(false);
    }
    for err in left_out {
        let (code, msg) = engine_error_to_wire(&err);
        notices::send_as(stream, Warning, &code, &msg, None)?;
    }
    Ok(true)
}

/// The `options` startup parameter, which carries the `-c name=value` pairs
/// a command line does: separated by whitespace, `-c name=value` or
/// `--name=value`, a backslash escaping the next character so a value may
/// contain a space. Anything of another shape is ignored: `options` also
/// carries switches that are no settings on the real server.
fn parse_startup_options(opts: &str) -> Vec<(String, String)> {
    let mut words: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut escaped = false;
    for ch in opts.chars() {
        if escaped {
            cur.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch.is_whitespace() {
            if !cur.is_empty() {
                words.push(core::mem::take(&mut cur));
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    let mut out: Vec<(String, String)> = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let w = &words[i];
        let pair = if w == "-c" {
            i += 1;
            words.get(i).cloned()
        } else if let Some(rest) = w.strip_prefix("-c") {
            Some(rest.to_string())
        } else {
            w.strip_prefix("--").map(ToString::to_string)
        };
        if let Some(p) = pair
            && let Some((k, v)) = p.split_once('=')
            && !k.is_empty()
        {
            out.push((k.to_string(), v.to_string()));
        }
        i += 1;
    }
    out
}
