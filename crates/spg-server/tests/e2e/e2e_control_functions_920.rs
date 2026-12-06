//! 9.2.0 — `pg_control_system`, `_checkpoint`, `_init` and `_recovery`
//! answer one row each, typed as PostgreSQL 18.6 types them, where every one
//! answered a single NULL; the cluster's identity and its last checkpoint
//! come through a restart. `pg_postmaster_start_time()` is a timestamptz,
//! the time this server started, where it was a fixed 2020 instant.

use crate::common;
use crate::e2e_pg_extended::{cells, open, read_until_ready, send_query, unique_tmpdir};

/// The rows `sql` answers, each cell as text, and the type of each column.
fn query(s: &mut std::net::TcpStream, sql: &str) -> (Vec<String>, Vec<u32>) {
    send_query(s, sql);
    let msgs = read_until_ready(s);
    assert!(msgs.iter().all(|m| m.ty != b'E'), "{sql}: an error");
    let text = |c: Option<Vec<u8>>| {
        c.map_or_else(
            || String::from("NULL"),
            |b| String::from_utf8_lossy(&b).into_owned(),
        )
    };
    let rows = msgs
        .iter()
        .filter(|m| m.ty == b'D')
        .map(|m| {
            cells(&m.body)
                .into_iter()
                .map(text)
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect();
    let desc = msgs
        .iter()
        .find(|m| m.ty == b'T')
        .expect("a RowDescription");
    // field: name NUL, table oid u32, column u16, type oid u32, ...
    let mut types = Vec::new();
    let mut at = 2;
    for _ in 0..u16::from_be_bytes([desc.body[0], desc.body[1]]) {
        at += desc.body[at..].iter().position(|b| *b == 0).unwrap() + 1;
        types.push(u32::from_be_bytes(
            desc.body[at + 6..at + 10].try_into().unwrap(),
        ));
        at += 18;
    }
    (rows, types)
}

fn one(s: &mut std::net::TcpStream, sql: &str) -> String {
    let (rows, _) = query(s, sql);
    assert_eq!(rows.len(), 1, "{sql}: {rows:?}");
    rows.into_iter().next().unwrap()
}

fn spawn(dir: &std::path::Path) -> (std::process::Child, common::ServerAddrs) {
    common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .arg("-")
        .arg_path(&dir.join("spg.wal"))
        .with_pgwire()
        .spawn()
}

#[test]
fn each_control_function_answers_one_row_as_pg_18_does() {
    let dir = unique_tmpdir();
    let (raw, addrs) = spawn(&dir);
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    // PostgreSQL 18.6's answers that do not depend on the cluster; SPG writes
    // no page checksums, which `SHOW data_checksums` says too
    assert_eq!(one(&mut s, "SHOW data_checksums"), "off");
    for (sql, want) in [
        (
            "SELECT * FROM pg_control_init()",
            "8|8192|131072|8192|16777216|64|32|1996|2048|t|0|t",
        ),
        ("SELECT * FROM pg_control_recovery()", "0/0|0|0/0|0/0|f"),
        (
            "SELECT pg_control_version, catalog_version_no FROM pg_control_system()",
            "1800|202506291",
        ),
        (
            "SELECT timeline_id, prev_timeline_id, full_page_writes, next_multixact_id, \
             next_multi_offset, oldest_xid_dbid, oldest_active_xid, oldest_multi_xid, \
             oldest_multi_dbid, oldest_commit_ts_xid, newest_commit_ts_xid \
             FROM pg_control_checkpoint()",
            "1|1|t|1|0|1|0|1|1|0|0",
        ),
        ("SELECT (pg_control_init()).max_index_columns", "32"),
        ("SELECT pg_typeof(pg_control_recovery())", "record"),
        (
            "SELECT pg_typeof(pg_postmaster_start_time()), pg_typeof(pg_conf_load_time())",
            "timestamp with time zone|timestamp with time zone",
        ),
        (
            "SELECT pg_postmaster_start_time() <= now(), \
             pg_postmaster_start_time() > now() - interval '1 day'",
            "t|t",
        ),
        (
            "SELECT checkpoint_lsn = redo_lsn, redo_wal_file = pg_walfile_name(redo_lsn), \
             next_xid LIKE '0:%', checkpoint_time = date_trunc('second', checkpoint_time) \
             FROM pg_control_checkpoint()",
            "t|t|t|t",
        ),
        (
            "SELECT count(*) FROM pg_proc WHERE proname LIKE 'pg_control_%'",
            "4",
        ),
        (
            "SELECT prorettype FROM pg_proc WHERE proname = 'pg_postmaster_start_time'",
            "1184",
        ),
        (
            "SELECT split_part(next_xid, ':', 2)::bigint > 0 FROM pg_control_checkpoint()",
            "t",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    let (_, types) = query(&mut s, "SELECT * FROM pg_control_checkpoint()");
    assert_eq!(
        types,
        [
            3220, 3220, 25, 23, 23, 16, 25, 26, 28, 28, 28, 26, 28, 28, 26, 28, 28, 1184
        ]
    );
    let (_, types) = query(&mut s, "SELECT pg_postmaster_start_time()");
    assert_eq!(types, [1184]);
}

#[test]
fn the_cluster_and_its_last_checkpoint_come_through_a_restart() {
    let dir = unique_tmpdir();
    let (system_id, checkpoint) = {
        let (raw, addrs) = spawn(&dir);
        let _guard = common::ChildGuard(raw);
        let mut s = open(addrs.pgwire.as_ref().unwrap());
        // the counters are the last checkpoint's: a table made since is past
        // them until the next one, as on PostgreSQL 18.6
        let past = "SELECT next_oid > 't'::regclass::oid FROM pg_control_checkpoint()";
        for (sql, want) in [
            ("CREATE TABLE t (i int)", None),
            (past, Some("f")),
            ("INSERT INTO t VALUES (1), (2)", None),
            ("CHECKPOINT", None),
            (past, Some("t")),
        ] {
            match want {
                Some(want) => assert_eq!(one(&mut s, sql), want, "{sql}"),
                None => {
                    send_query(&mut s, sql);
                    read_until_ready(&mut s);
                }
            }
        }
        let id = one(&mut s, "SELECT system_identifier FROM pg_control_system()");
        assert_ne!(id, "0");
        let checkpoint = one(&mut s, "SELECT checkpoint_lsn FROM pg_control_checkpoint()");
        assert_ne!(
            checkpoint, "0/0",
            "a checkpoint after writes moves the redo point"
        );
        // the log goes on past the checkpoint's LSN, as on PostgreSQL 18.6:
        // there with the checkpoint record, here with the record naming the
        // release that writes the new file
        assert_eq!(
            one(
                &mut s,
                "SELECT pg_current_wal_lsn() > checkpoint_lsn FROM pg_control_checkpoint()"
            ),
            "t"
        );
        (id, checkpoint)
    };
    let (raw, addrs) = spawn(&dir);
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    assert_eq!(
        one(&mut s, "SELECT system_identifier FROM pg_control_system()"),
        system_id
    );
    assert_eq!(
        one(&mut s, "SELECT checkpoint_lsn FROM pg_control_checkpoint()"),
        checkpoint
    );
}

/// A statement over the server's own protocol, run to its completion.
fn native(s: &mut std::net::TcpStream, sql: &str) {
    use std::io::{Read, Write};
    let mut out = Vec::new();
    spg_wire::encode(&spg_wire::build_query(sql), &mut out).unwrap();
    s.write_all(&out).unwrap();
    loop {
        let mut header = [0u8; spg_wire::FRAME_HEADER_LEN];
        s.read_exact(&mut header).unwrap();
        let len = u32::from_le_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let mut payload = vec![0u8; len];
        s.read_exact(&mut payload).unwrap();
        match spg_wire::Op::from_byte(header[4]).unwrap() {
            spg_wire::Op::CommandComplete => return,
            spg_wire::Op::ErrorResponse => panic!("{sql}: an error"),
            _ => {}
        }
    }
}

#[test]
fn without_a_wal_the_snapshot_a_statement_writes_is_the_checkpoint() {
    let dir = unique_tmpdir();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .arg("-")
        .arg("-")
        .with_pgwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    let past =
        |t: &str| format!("SELECT next_oid > '{t}'::regclass::oid FROM pg_control_checkpoint()");
    // each statement that changes the catalog writes the database file, over
    // either protocol, and holds the table it made
    send_query(&mut s, "CREATE TABLE t (i int)");
    read_until_ready(&mut s);
    assert_eq!(one(&mut s, &past("t")), "t");
    let mut n = common::connect_to(&addrs.native);
    native(&mut n, "CREATE TABLE u (i int)");
    assert_eq!(one(&mut s, &past("u")), "t");
    assert_eq!(
        one(&mut s, "SELECT checkpoint_lsn FROM pg_control_checkpoint()"),
        "0/0"
    );
    // an id handed out writes nothing; the checkpoint after it records it,
    // as on PostgreSQL 18.6
    let xid = "SELECT split_part(next_xid, ':', 2) FROM pg_control_checkpoint()";
    let before = one(&mut s, xid);
    assert_eq!(one(&mut s, "SELECT txid_current() > 0"), "t");
    send_query(&mut s, "CHECKPOINT");
    read_until_ready(&mut s);
    let after = one(&mut s, xid);
    assert!(
        after.parse::<u64>().unwrap() > before.parse::<u64>().unwrap(),
        "{before} -> {after}"
    );
}

#[test]
fn current_transaction_ids_and_snapshots_have_their_declared_wire_types() {
    let dir = unique_tmpdir();
    let (raw, addrs) = spawn(&dir);
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    assert_eq!(
        one(
            &mut s,
            "SELECT pg_typeof(pg_current_xact_id()),              pg_typeof(pg_current_xact_id_if_assigned()), pg_typeof(pg_current_snapshot()),              pg_typeof(txid_current_snapshot()), pg_typeof(txid_current())",
        ),
        "xid8|xid8|pg_snapshot|txid_snapshot|bigint"
    );
    let (rows, oids) = query(
        &mut s,
        "SELECT pg_current_xact_id(), pg_current_xact_id_if_assigned(),          pg_current_snapshot(), txid_current_snapshot()",
    );
    assert_eq!(oids, [5069, 5069, 5038, 2970]);
    assert_eq!(rows.len(), 1);
    let fields: Vec<_> = rows[0].split('|').collect();
    assert_eq!(fields.len(), 4);
    assert!(fields[0].parse::<u64>().unwrap() > 0);
    assert_eq!(fields[0], fields[1]);
    assert_eq!(fields[2], fields[3]);
    assert_eq!(fields[2].split(':').count(), 3);
}

#[test]
fn transaction_snapshots_and_xid8_are_sent_in_postgresql_binary_format() {
    use crate::e2e_pg_extended::{send_bind_binary_results, send_execute, send_parse, send_sync};
    let dir = unique_tmpdir();
    let (raw, addrs) = spawn(&dir);
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    send_parse(
        &mut s,
        "snapshot",
        "SELECT '4294967300:4294967310:4294967301,4294967309'::pg_snapshot,          '4294967300:4294967310:4294967301,4294967309'::txid_snapshot,          '4294967301'::xid8",
    );
    send_bind_binary_results(&mut s, "portal", "snapshot");
    send_execute(&mut s, "portal");
    send_sync(&mut s);
    let replies = read_until_ready(&mut s);
    assert!(!replies.iter().any(|m| m.ty == b'E'));
    let row = cells(&replies.iter().find(|m| m.ty == b'D').unwrap().body);
    let snapshot = [
        2_u32.to_be_bytes().as_slice(),
        4_294_967_300_u64.to_be_bytes().as_slice(),
        4_294_967_310_u64.to_be_bytes().as_slice(),
        4_294_967_301_u64.to_be_bytes().as_slice(),
        4_294_967_309_u64.to_be_bytes().as_slice(),
    ]
    .concat();
    assert_eq!(
        row,
        [
            Some(snapshot.clone()),
            Some(snapshot),
            Some(4_294_967_301_u64.to_be_bytes().to_vec())
        ]
    );
}
