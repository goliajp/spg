//! 9.2.0 — a timestamp sent in binary over the extended protocol is what
//! its declared type says, as on PostgreSQL 18.6: a timestamptz is an
//! instant and a timestamp a reading of the session's clock. Under a
//! named session zone SPG moved a timestamptz by the zone's offset, so a
//! driver that binds instants in binary (sqlx does) stored them hours off.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{read_until_ready, send_msg};
use crate::e2e_table_locks_920::{ok, unique_dir};
use std::net::TcpStream;

/// Insert `k` and 2024-01-01 12:00 UTC bound in binary as type `oid`.
fn insert_bound(s: &mut TcpStream, k: &str, oid: u32) {
    let micros: i64 = 1_704_110_400_000_000 - 946_684_800_000_000;
    let mut parse = format!("\0INSERT INTO bt VALUES ('{k}', $1)\0").into_bytes();
    parse.extend_from_slice(&1u16.to_be_bytes());
    parse.extend_from_slice(&oid.to_be_bytes());
    send_msg(s, b'P', &parse);
    let mut bind = b"\0\0".to_vec();
    for n in [1u16, 1, 1] {
        bind.extend_from_slice(&n.to_be_bytes());
    }
    bind.extend_from_slice(&8i32.to_be_bytes());
    bind.extend_from_slice(&micros.to_be_bytes());
    bind.extend_from_slice(&0u16.to_be_bytes());
    send_msg(s, b'B', &bind);
    send_msg(s, b'E', &[0, 0, 0, 0, 0]);
    send_msg(s, b'S', &[]);
    let msgs = read_until_ready(s);
    assert!(msgs.iter().all(|m| m.ty != b'E'), "{k}: refused");
}

#[test]
fn a_bound_timestamp_is_what_its_type_says() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "SET TIME ZONE 'Asia/Kolkata'");
    ok(&mut s, "CREATE TABLE bt (k text, t timestamptz)");
    insert_bound(&mut s, "tz", 1184);
    insert_bound(&mut s, "naive", 1114);
    // inside a transaction too, which runs and logs by another road
    ok(&mut s, "BEGIN");
    insert_bound(&mut s, "tx tz", 1184);
    insert_bound(&mut s, "tx naive", 1114);
    ok(&mut s, "COMMIT");
    // and so they are after the log is replayed
    let child = crate::e2e_drop_column_920::across_restarts(&dir, child, |s| {
        ok(s, "SET TIME ZONE 'UTC'");
        assert_eq!(
            one(
                s,
                "SELECT string_agg(k || ' ' || t::text, ', ' ORDER BY k) FROM bt"
            ),
            "naive 2024-01-01 06:30:00+00, tx naive 2024-01-01 06:30:00+00, \
             tx tz 2024-01-01 12:00:00+00, tz 2024-01-01 12:00:00+00"
        );
    });
    let mut child = child;
    let _ = child.kill();
}
