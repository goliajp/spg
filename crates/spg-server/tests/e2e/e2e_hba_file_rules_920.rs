//! 9.2.0 — `pg_hba_file_rules` lists the rules of `SPG_HBA_FILE`, as
//! PostgreSQL 18.6 lists the same file (served with ssl on, as SPG is); it
//! was empty. A comma list of databases or users is a list, as on PG: it
//! named one database called `app,reports`.

use crate::common;
use crate::e2e_pg_extended::{cells, open, read_until_ready, send_query, unique_tmpdir};

const RULES: &str = "# test rules
local   all             all                                     trust
host    all             all             127.0.0.1/32            trust
host    all             all             ::1/128                 trust
host    app,reports     alice,bob       10.0.0.0/8              scram-sha-256
host    all             all             192.168.1.0 255.255.255.0   password
hostssl sales           all             2001:db8::/64           scram-sha-256
hostnossl all           mallory         all                     reject

host    all             all             all                     scram-sha-256
";

fn rows(s: &mut std::net::TcpStream, sql: &str) -> Vec<String> {
    send_query(s, sql);
    let msgs = read_until_ready(s);
    if let Some(e) = msgs.iter().find(|m| m.ty == b'E') {
        panic!("{sql}: {}", String::from_utf8_lossy(&e.body));
    }
    let text = |c: Option<Vec<u8>>| {
        c.map_or_else(String::new, |b| String::from_utf8_lossy(&b).into_owned())
    };
    msgs.iter()
        .filter(|m| m.ty == b'D')
        .map(|m| {
            cells(&m.body)
                .into_iter()
                .map(text)
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect()
}

#[test]
fn the_rules_of_the_hba_file_are_listed_as_pg_lists_them() {
    let dir = unique_tmpdir();
    let file = dir.join("hba.conf");
    std::fs::write(&file, RULES).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .env("SPG_HBA_FILE", file.display().to_string())
        .with_pgwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    let cols = "rule_number, line_number, type, database, user_name, address, netmask, \
                auth_method, options, error";
    for sql in [
        format!("SELECT {cols} FROM pg_hba_file_rules ORDER BY 1"),
        format!("SELECT {cols} FROM pg_hba_file_rules() ORDER BY 1"),
    ] {
        assert_eq!(
            rows(&mut s, &sql),
            [
                "1|2|local|{all}|{all}|||trust||",
                "2|3|host|{all}|{all}|127.0.0.1|255.255.255.255|trust||",
                "3|4|host|{all}|{all}|::1|ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff|trust||",
                "4|5|host|{app,reports}|{alice,bob}|10.0.0.0|255.0.0.0|scram-sha-256||",
                "5|6|host|{all}|{all}|192.168.1.0|255.255.255.0|password||",
                "6|7|hostssl|{sales}|{all}|2001:db8::|ffff:ffff:ffff:ffff::|scram-sha-256||",
                "7|8|hostnossl|{all}|{mallory}|all||reject||",
                "8|10|host|{all}|{all}|all||scram-sha-256||",
            ],
            "{sql}"
        );
    }
    assert_eq!(
        rows(&mut s, "SELECT DISTINCT file_name FROM pg_hba_file_rules"),
        [file.display().to_string()]
    );
}

#[test]
fn without_a_file_there_are_no_rules() {
    let dir = unique_tmpdir();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    assert_eq!(
        rows(&mut s, "SELECT count(*) FROM pg_hba_file_rules"),
        ["0"]
    );
}
