//! The settings only the server knows, for SHOW, `current_setting` and
//! `pg_settings`: where it listens, where its data is, that it takes SSL,
//! its connection cap and its authentication file. A setting it has not
//! noted keeps PostgreSQL's compiled-in default.

use std::sync::Mutex;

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
    // the zone initdb writes into postgresql.conf on PostgreSQL's image
    if matches!(name.as_str(), "timezone" | "log_timezone") {
        return Some((String::from("Etc/UTC"), "configuration file"));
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
