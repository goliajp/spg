//! 9.2.0 — a timestamptz the wire renders in a fixed-offset session zone
//! shows the abbreviation PostgreSQL 18.6 shows: the zone's name (`JST`
//! for `'JST-9'`, `+09` for `'+9'`) and nothing for a bare offset
//! (`'+05:30'`), where SPG printed the offset in digits.

use crate::common;
use crate::e2e_pg_extended::{local_spawn, open, read_until_ready, send_query, unique_tmpdir};

fn first_cell(s: &mut std::net::TcpStream, sql: &str) -> Option<String> {
    send_query(s, sql);
    let msgs = read_until_ready(s);
    assert!(msgs.iter().all(|m| m.ty != b'E'), "{sql}");
    let row = msgs.iter().find(|m| m.ty == b'D')?;
    let n = i32::from_be_bytes(row.body[2..6].try_into().unwrap());
    let end = 6 + usize::try_from(n).ok()?;
    Some(String::from_utf8_lossy(&row.body[6..end]).into_owned())
}

#[test]
fn a_fixed_zone_shows_its_own_abbreviation() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "SET datestyle = 'Postgres'",
        "CREATE TABLE tw (t timestamptz)",
        "INSERT INTO tw VALUES ('2024-07-15 10:30:00+00')",
    ] {
        send_query(&mut s, sql);
        read_until_ready(&mut s);
    }
    for (zone, want) in [
        ("+05:30", "Mon Jul 15 05:00:00 2024 "),
        ("JST-9", "Mon Jul 15 19:30:00 2024 JST"),
        ("+9", "Mon Jul 15 19:30:00 2024 +09"),
    ] {
        send_query(&mut s, &format!("SET TIME ZONE '{zone}'"));
        read_until_ready(&mut s);
        assert_eq!(
            first_cell(&mut s, "SELECT t FROM tw").as_deref(),
            Some(want),
            "{zone}"
        );
    }
}
