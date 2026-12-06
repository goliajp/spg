//! 9.2.0 — an instant cast to a local type inside VALUES is read in the
//! session's time zone.
//!
//! VALUES is evaluated by a context-free literal walker, which converted
//! `timestamptz` to `timestamp` / `date` as though every session were on
//! UTC. Measured on the published 9.1.0 under `SET TIME ZONE
//! 'Asia/Tokyo'`: `INSERT … VALUES (now()::timestamp)` stored a value
//! nine hours behind the one PostgreSQL 18 stores, `now()::text` lost its
//! `+09`, while
//! `INSERT … SELECT now()::timestamp` — the full evaluator — was right.
//!
//! The witness is taken from the SAME statement: the instant is stored
//! alongside the local value, and the comparison runs through
//! `AT TIME ZONE`, which the evaluator computes. No wall clock involved.

use crate::common;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;

const READ_TIMEOUT: Duration = Duration::from_secs(60);

fn unique_dir(tag: &str) -> PathBuf {
    let nanos = crate::common::unique_nanos();
    let p = common::tmp_base().join(format!("spg-values-zone-{tag}-{nanos}"));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn pg_msg(s: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut header = [0u8; 5];
    s.read_exact(&mut header).expect("pg header");
    let ty = header[0];
    let len = u32::from_be_bytes([header[1], header[2], header[3], header[4]]) as usize;
    let mut body = vec![0u8; len.saturating_sub(4)];
    if !body.is_empty() {
        s.read_exact(&mut body).expect("pg body");
    }
    (ty, body)
}

fn pg_connect(addr: &str) -> TcpStream {
    let mut s = common::connect_to(addr);
    s.set_read_timeout(Some(READ_TIMEOUT)).unwrap();
    let mut body = Vec::new();
    body.extend_from_slice(&196_608u32.to_be_bytes());
    body.extend_from_slice(b"user\0bench\0\0");
    let total = (body.len() + 4) as u32;
    let mut out = Vec::new();
    out.extend_from_slice(&total.to_be_bytes());
    out.extend_from_slice(&body);
    s.write_all(&out).unwrap();
    loop {
        if pg_msg(&mut s).0 == b'Z' {
            break;
        }
    }
    s
}

/// Run `sql` over the simple protocol; the first column of the first row.
fn scalar(s: &mut TcpStream, sql: &str) -> String {
    let mut b = sql.as_bytes().to_vec();
    b.push(0);
    let mut q: Vec<u8> = vec![b'Q'];
    q.extend_from_slice(&((b.len() + 4) as u32).to_be_bytes());
    q.extend_from_slice(&b);
    s.write_all(&q).unwrap();
    let mut value = None;
    loop {
        let (ty, body) = pg_msg(s);
        match ty {
            b'D' if value.is_none() => {
                let len = i32::from_be_bytes([body[2], body[3], body[4], body[5]]) as usize;
                value = Some(String::from_utf8_lossy(&body[6..6 + len]).into_owned());
            }
            b'E' => panic!("{sql}: {}", String::from_utf8_lossy(&body)),
            b'Z' => break,
            _ => {}
        }
    }
    value.unwrap_or_default()
}

#[test]
fn values_reads_an_instant_into_local_types_in_the_session_zone() {
    let dir = unique_dir("tokyo");
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_pgwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let mut s = pg_connect(addrs.pgwire.as_ref().expect("pgwire"));
    scalar(
        &mut s,
        "CREATE TABLE z (ts timestamp, d date, txt text, at timestamptz)",
    );
    scalar(&mut s, "SET TIME ZONE 'Asia/Tokyo'");
    scalar(
        &mut s,
        "INSERT INTO z VALUES (now()::timestamp, now()::date, now()::text, now())",
    );
    assert_eq!(
        scalar(&mut s, "SELECT ts = (at AT TIME ZONE 'Asia/Tokyo') FROM z"),
        "t",
        "the timestamp is Tokyo's wall clock at the stored instant"
    );
    // Only discriminating while Tokyo and UTC are on different dates
    // (15:00-24:00 UTC); outside that window the old code passes it too.
    // The timestamp above is the witness that always tells them apart.
    assert_eq!(
        scalar(
            &mut s,
            "SELECT d = (at AT TIME ZONE 'Asia/Tokyo')::date FROM z"
        ),
        "t",
        "the date is Tokyo's"
    );
    assert_eq!(
        scalar(&mut s, "SELECT right(txt, 3) FROM z"),
        "+09",
        "the text is rendered in Tokyo, offset and all"
    );
}

#[test]
fn date_assignments_use_the_session_calendar_before_partition_routing() {
    let dir = unique_dir("date-assignment");
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_pgwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let mut s = pg_connect(addrs.pgwire.as_ref().expect("pgwire"));
    scalar(&mut s, "SET TIME ZONE 'Asia/Tokyo'");
    scalar(&mut s, "CREATE TABLE local_dates (id int, d date)");
    scalar(
        &mut s,
        "INSERT INTO local_dates VALUES (1, TIMESTAMPTZ '2024-01-01 16:00:00+00')",
    );
    scalar(
        &mut s,
        "INSERT INTO local_dates (d, id) VALUES (TIMESTAMPTZ '2024-01-02 04:00:00+09', 2)",
    );
    assert_eq!(
        scalar(
            &mut s,
            "SELECT string_agg(d::text, ',' ORDER BY id) FROM local_dates"
        ),
        "2024-01-02,2024-01-02"
    );
    scalar(
        &mut s,
        "CREATE TABLE routed_dates (d date) PARTITION BY RANGE (d);
         CREATE TABLE first_day PARTITION OF routed_dates FOR VALUES FROM ('2024-01-01') TO ('2024-01-02');
         CREATE TABLE second_day PARTITION OF routed_dates FOR VALUES FROM ('2024-01-02') TO ('2024-01-03');
         INSERT INTO routed_dates VALUES (TIMESTAMPTZ '2024-01-01 16:00:00+00')",
    );
    assert_eq!(scalar(&mut s, "SELECT d FROM second_day"), "2024-01-02");
    assert_eq!(scalar(&mut s, "SELECT count(*) FROM first_day"), "0");
}

#[test]
fn timestamp_values_preserve_the_expression_time_zone_type() {
    let dir = unique_dir("timestamp-assignment");
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_pgwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let mut s = pg_connect(addrs.pgwire.as_ref().expect("pgwire"));
    scalar(&mut s, "SET TIME ZONE 'Asia/Tokyo'");
    scalar(
        &mut s,
        "CREATE TABLE local_instants (id int, t timestamptz)",
    );
    scalar(
        &mut s,
        "INSERT INTO local_instants VALUES (1, to_timestamp(0))",
    );
    scalar(
        &mut s,
        "INSERT INTO local_instants (t, id) VALUES
           (TIMESTAMP '2024-01-01' AT TIME ZONE 'UTC', 2),
           (TIMESTAMPTZ '2024-01-01 00:00+00' AT TIME ZONE 'UTC', 3),
           ('2024-01-01 00:00'::timestamptz, 4)",
    );
    for (id, expected) in [
        (1, "1970-01-01 09:00:00+09"),
        (2, "2024-01-01 09:00:00+09"),
        (3, "2024-01-01 00:00:00+09"),
        (4, "2024-01-01 00:00:00+09"),
    ] {
        assert_eq!(
            scalar(
                &mut s,
                &format!("SELECT t FROM local_instants WHERE id={id}")
            ),
            expected
        );
    }
}

#[test]
fn prepared_timestamp_values_route_to_the_partition_that_holds_the_instant() {
    let dir = unique_dir("partitioned-instant");
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_pgwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let mut s = pg_connect(addrs.pgwire.as_ref().expect("pgwire"));
    scalar(
        &mut s,
        "SET TIME ZONE 'Asia/Tokyo';
         CREATE TABLE routed_instants (t timestamptz) PARTITION BY RANGE (t);
         CREATE TABLE before_epoch PARTITION OF routed_instants
           FOR VALUES FROM (MINVALUE) TO ('1970-01-01 00:00+00');
         CREATE TABLE after_epoch PARTITION OF routed_instants
           FOR VALUES FROM ('1970-01-01 00:00+00') TO (MAXVALUE);
         PREPARE save_instant (float8) AS
           INSERT INTO routed_instants VALUES (to_timestamp($1));
         EXECUTE save_instant(0)",
    );
    assert_eq!(
        scalar(&mut s, "SELECT t FROM after_epoch"),
        "1970-01-01 09:00:00+09"
    );
    assert_eq!(scalar(&mut s, "SELECT count(*) FROM before_epoch"), "0");
}

#[test]
fn replay_preserves_legacy_temporal_assignments_and_keeps_new_writes() {
    use crate::e2e_drop_column_920::{one, start};
    use crate::e2e_table_locks_920::ok;

    // Captured after SIGKILL of 9.1.0, before any checkpoint.
    let dir = unique_dir("legacy-wal");
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/zoned-assignment/910-wal/d.wal");
    std::fs::copy(fixture, dir.join("d.wal")).unwrap();

    let dates = "SELECT string_agg(d::text, ',' ORDER BY d) FROM ordinary_dates";
    let instants = "SELECT string_agg(t::text, ',' ORDER BY t) FROM ordinary_instants";
    let (child, mut s) = start(&dir);
    let mut child = common::ChildGuard(child);
    ok(&mut s, "SET TIME ZONE 'Asia/Tokyo'");
    assert_eq!(one(&mut s, dates), "2024-01-01");
    assert_eq!(
        one(&mut s, instants),
        "1970-01-01 00:00:00+09,2024-01-01 00:00:00+09"
    );
    ok(
        &mut s,
        "INSERT INTO ordinary_dates VALUES (TIMESTAMPTZ '2024-01-01 16:00+00');
         INSERT INTO ordinary_instants VALUES (to_timestamp(0))",
    );
    child.0.kill().unwrap();
    child.0.wait().unwrap();

    let (child, mut s) = start(&dir);
    let _child = common::ChildGuard(child);
    ok(&mut s, "SET TIME ZONE 'Asia/Tokyo'");
    assert_eq!(one(&mut s, dates), "2024-01-01,2024-01-02");
    assert_eq!(
        one(&mut s, instants),
        "1970-01-01 00:00:00+09,1970-01-01 09:00:00+09,2024-01-01 00:00:00+09"
    );
}
