//! The settings only the server knows, for SHOW, `current_setting` and
//! `pg_settings`: where it listens, where its data is, that it takes SSL,
//! its connection cap and its authentication file. A setting it has not
//! noted keeps PostgreSQL's compiled-in default.

use std::sync::{Mutex, OnceLock};

/// `(name, value, source)`, as `pg_settings` reports the source.
static SETTINGS: Mutex<Vec<(&'static str, String, &'static str)>> = Mutex::new(Vec::new());

pub(crate) fn note(name: &'static str, value: String, source: &'static str) {
    if let Ok(mut s) = SETTINGS.lock() {
        s.retain(|(n, ..)| *n != name);
        s.push((name, value, source));
    }
}

/// The server's value of `name` and where it came from.
pub(crate) fn lookup(name: &str) -> Option<(String, &'static str)> {
    let name = name.to_ascii_lowercase();
    if matches!(name.as_str(), "timezone" | "log_timezone") {
        return Some((server_zone().to_owned(), "configuration file"));
    }
    if name == "hba_file" {
        let file = crate::hba_view::file();
        return (!file.file_name.is_empty()).then_some((file.file_name, "override"));
    }
    let s = SETTINGS.lock().ok()?;
    s.iter()
        .find(|(n, ..)| *n == name.as_str())
        .map(|(_, v, source)| (v.clone(), *source))
}

/// The zone initdb writes into postgresql.conf, as on PostgreSQL's image:
/// the `TZ` the server starts with, in its canonical spelling, or Etc/UTC.
/// A `TZ` no zone file and no POSIX string reads is what the C library
/// makes of it, its leading letters at offset 0 (`BOGUS0` for
/// `Bogus/Zone`).
fn server_zone() -> &'static str {
    static ZONE: OnceLock<String> = OnceLock::new();
    ZONE.get_or_init(|| {
        let tz = std::env::var("TZ").unwrap_or_default();
        if tz.is_empty() {
            return String::from("Etc/UTC");
        }
        if let Some(canon) = spg_tzif::tz_canonical(&tz) {
            return canon;
        }
        let letters: String = tz.chars().take_while(char::is_ascii_alphabetic).collect();
        if letters.len() < 3 {
            return String::from("Etc/UTC");
        }
        format!("{}0", letters.to_ascii_uppercase())
    })
}

/// The `-c` settings, validated by applying them as `SET` does: an unknown
/// name stops the boot and says which. Built as an AST, as the startup
/// packet's are, since a reparsed value can carry a quote or `;`.
pub(crate) fn apply_at_boot(engine: &mut spg_engine::Engine, settings: &[(String, String)]) {
    for (k, v) in settings {
        let stmt = spg_sql::ast::Statement::SetParameter {
            name: k.clone(),
            value: spg_sql::ast::SetValue::String(v.clone()),
            local: false,
        };
        if let Err(e) = engine.execute_prepared(stmt, &[]) {
            eprintln!("spg-server: fatal: -c {k}={v}: {e}");
            std::process::exit(1);
        }
    }
}
