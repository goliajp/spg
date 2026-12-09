//! 9.2.0 — a parameter declared timestamp is the same constant whichever way
//! its statement runs: in a transaction, autocommit (where the commit queue
//! runs the bind-final text), and replayed from the log after a restart. Bound
//! as bare text, the text met `+ interval` and `date_trunc` as an untyped
//! constant, which reads as a timestamptz. Expected values are what PostgreSQL
//! 18.6 answered in an Asia/Tokyo session.

use crate::common;
use crate::e2e_bind_session_zone_920::{query, text};
use crate::e2e_pg_extended::{open, unique_tmpdir};

const WRITES: [&str; 4] = [
    "INSERT INTO f1(k, txt) VALUES ($1, $2 + interval '1 day')",
    "INSERT INTO f1(k, txt) VALUES ($1, date_trunc('day', $2))",
    "INSERT INTO f1(k, tz) VALUES ($1, $2 + interval '1 day')",
    "UPDATE f1 SET txt = $2 + interval '2 day' WHERE k = $1",
];

const READ: &str = "SELECT string_agg(k || '=' || coalesce(txt, '-') || '/' || \
                    coalesce(tz::text, '-'), ' ' ORDER BY k) FROM f1";

#[test]
fn a_bound_timestamp_is_one_constant_in_a_transaction_autocommit_and_replay() {
    let dir = unique_tmpdir();
    let spawn = || {
        common::ServerBuilder::new()
            .arg_path(&dir.join("d.spgdb"))
            .arg("-")
            .arg_path(&dir.join("d.wal"))
            .with_pgwire()
            .spawn()
    };
    let (raw, addrs) = spawn();
    let child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "SET TIME ZONE 'Asia/Tokyo'",
        "CREATE TABLE f1 (k text, txt text, tz timestamptz)",
        "INSERT INTO f1(k) VALUES ('a3'), ('t3')",
    ] {
        assert_eq!(query(&mut s, sql), "", "{sql}");
    }
    for (i, sql) in WRITES.iter().enumerate() {
        let at = "2024-01-01 05:00";
        assert_eq!(text(&mut s, sql, &[25, 1114], &[&format!("a{i}"), at]), "");
        assert_eq!(query(&mut s, "BEGIN"), "");
        assert_eq!(text(&mut s, sql, &[25, 1114], &[&format!("t{i}"), at]), "");
        assert_eq!(query(&mut s, "COMMIT"), "");
    }
    let want = "a0=2024-01-02 05:00:00/- a1=2024-01-01 00:00:00/- \
                a2=-/2024-01-02 05:00:00+09 a3=2024-01-03 05:00:00/- \
                t0=2024-01-02 05:00:00/- t1=2024-01-01 00:00:00/- \
                t2=-/2024-01-02 05:00:00+09 t3=2024-01-03 05:00:00/-";
    assert_eq!(query(&mut s, READ), want);
    drop(s);
    drop(child);
    let (raw, addrs) = spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    assert_eq!(query(&mut s, "SET TIME ZONE 'Asia/Tokyo'"), "");
    assert_eq!(query(&mut s, READ), want, "after replay");
}
