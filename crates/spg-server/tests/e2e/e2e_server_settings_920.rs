//! 9.2.0 — the settings only the server knows report what it was started
//! with: `port` and `listen_addresses` where pg-wire listens, `ssl` on (it
//! answers every SSLRequest with TLS), `data_directory` where the database
//! file is, `max_connections` and `hba_file` as configured. They read
//! PostgreSQL's compiled-in defaults (`5432`, `localhost`, `off`, empty)
//! whatever the server did. `pg_settings` keeps that default as `boot_val`
//! and reports the server's value as the setting and `reset_val`.

use crate::common;
use crate::e2e_pg_extended::{open, read_until_ready, send_query, unique_tmpdir};

/// The text cells of every row `sql` returns.
fn rows(s: &mut std::net::TcpStream, sql: &str) -> Vec<String> {
    send_query(s, sql);
    let msgs = read_until_ready(s);
    assert!(msgs.iter().all(|m| m.ty != b'E'), "{sql}");
    msgs.iter()
        .filter(|m| m.ty == b'D')
        .map(|m| {
            let mut at = 2;
            let mut cells = Vec::new();
            for _ in 0..u16::from_be_bytes([m.body[0], m.body[1]]) {
                let n = i32::from_be_bytes(m.body[at..at + 4].try_into().unwrap());
                at += 4;
                if n < 0 {
                    cells.push(String::new());
                } else {
                    let end = at + usize::try_from(n).unwrap();
                    cells.push(String::from_utf8_lossy(&m.body[at..end]).into_owned());
                    at = end;
                }
            }
            cells.join("|")
        })
        .collect()
}

#[test]
fn server_settings_report_what_the_server_runs_with() {
    let dir = unique_tmpdir();
    let hba = dir.join("hba.conf");
    std::fs::write(&hba, "host all all 127.0.0.1/32 trust\n").unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .env("SPG_MAX_CONNECTIONS", "7")
        .env("SPG_HBA_FILE", hba.display().to_string())
        .spawn();
    let _guard = common::ChildGuard(raw);
    let addr = addrs.pgwire.as_ref().unwrap();
    let port = addr.rsplit(':').next().unwrap();
    let mut s = open(addr);
    let data = std::path::absolute(&dir).unwrap().display().to_string();
    let hba = std::path::absolute(&hba).unwrap().display().to_string();
    for (name, want) in [
        ("port", port),
        ("listen_addresses", "127.0.0.1"),
        ("ssl", "on"),
        ("max_connections", "7"),
        ("data_directory", data.as_str()),
        ("hba_file", hba.as_str()),
    ] {
        assert_eq!(rows(&mut s, &format!("SHOW {name}")), [want], "{name}");
        assert_eq!(
            rows(&mut s, &format!("SELECT current_setting('{name}')")),
            [want],
            "{name}"
        );
    }
    assert_eq!(
        rows(
            &mut s,
            "SELECT name, source, boot_val, reset_val = setting FROM pg_settings \
             WHERE name IN ('port', 'ssl', 'data_directory', 'max_connections') ORDER BY 1"
        ),
        [
            "data_directory|override||t",
            "max_connections|environment variable|100|t",
            "port|environment variable|5432|t",
            "ssl|override|off|t",
        ]
    );
}
