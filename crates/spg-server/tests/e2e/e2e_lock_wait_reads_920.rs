//! 9.2.0 — a statement waiting for a lock is not run again for every
//! statement another connection finishes.
//!
//! A waiting statement sleeps until something it may be waiting for is
//! given up. Every statement used to report a release when it ended, even a
//! read-only SELECT that held nothing, so under a read load each waiter ran
//! its whole statement again once per finished statement: thousands of
//! times a second, more than the timer it replaced. Only a release that
//! gave something up may wake a waiter.

use crate::common;
use crate::e2e_copy_903::{ok, open, rows};
use crate::e2e_lock_wait_sleeps_920::{answered_promptly, hold_rows, until_waiting, waiter};
use spg_wire::{Frame, Op, encode};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

/// How long the other connection reads while the statement waits.
const READING: Duration = Duration::from_secs(3);
/// Runs of the waiting statement allowed over [`READING`]: its sleep is
/// bounded at 100 ms, so about 30 come from the bound alone.
const RUNS: u64 = 90;

/// The native `Stats` op's `lock_wait_retries`: how many lock waits ended,
/// each followed by a run of the statement.
fn lock_waits(s: &mut TcpStream) -> u64 {
    let mut out = Vec::new();
    encode(&spg_wire::build_stats_request(), &mut out).unwrap();
    s.write_all(&out).unwrap();
    let mut hdr = [0u8; spg_wire::FRAME_HEADER_LEN];
    s.read_exact(&mut hdr).unwrap();
    let plen = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as usize;
    let op = Op::from_byte(hdr[4]).unwrap();
    assert_eq!(op, Op::StatsResponse, "Stats answered with {op:?}");
    let mut payload = vec![0u8; plen];
    s.read_exact(&mut payload).unwrap();
    let body = spg_wire::parse_stats_response(&Frame { op, payload })
        .unwrap()
        .to_string();
    body.lines()
        .find_map(|l| l.strip_prefix("lock_wait_retries="))
        .unwrap_or_else(|| panic!("Stats has no lock_wait_retries:\n{body}"))
        .trim()
        .parse()
        .unwrap()
}

#[test]
fn read_only_statements_do_not_rerun_a_waiting_statement() {
    let dir = common::tmp_base().join(format!("spg-e2e-lockwait-reads-{}", common::unique_nanos()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let addr = addrs.pgwire.unwrap();
    let mut native = TcpStream::connect(&addrs.native).unwrap();
    native
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut a = open(&addr);
    hold_rows(&mut a, 1);
    let (bp, b) = waiter(&addr, &[], "UPDATE t SET v = 2 WHERE id = 1", false);
    until_waiting(&mut a, &bp);
    let mut reader = open(&addr);
    let before = lock_waits(&mut native);
    let from = Instant::now();
    let mut reads = 0u64;
    while from.elapsed() < READING {
        rows(&mut reader, "SELECT 1");
        rows(&mut reader, "SELECT v FROM t WHERE id = 1");
        reads += 2;
    }
    let runs = lock_waits(&mut native) - before;
    let since = Instant::now();
    ok(&mut a, "COMMIT");
    answered_promptly("the waiting UPDATE", b, since, "UPDATE 1");
    eprintln!("{reads} read-only statements ran; the waiting statement ran {runs} times");
    assert!(
        reads >= 3 * RUNS,
        "only {reads} reads ran in {READING:?}: too few to tell"
    );
    assert!(
        runs <= RUNS,
        "the waiting statement ran {runs} times while {reads} read-only statements ran"
    );
}
