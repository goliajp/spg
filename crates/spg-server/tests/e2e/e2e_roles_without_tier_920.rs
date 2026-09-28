//! 9.2.0 — a role made with PostgreSQL's spelling, over the native protocol.

use crate::e2e_rbac::{
    ChildGuard, connect_to, drain_until_complete, login_admin, login_user, read_frame, send,
    spawn_server, unique_tmpdir,
};
use spg_wire::{Op, build_query, parse_error_response};

/// 9.2.0 — a role made with PostgreSQL's spelling has no tier: it reads
/// and writes what it was granted, no more and no less. As `readonly` it
/// read every table and was refused the INSERT it was granted.
#[test]
fn a_role_without_a_tier_acts_on_its_grants() {
    let dir = unique_tmpdir();
    let db = dir.join("spg.db");
    let (raw_child, addr) = spawn_server(&db, Some("admin-pw"));
    let _child = ChildGuard(raw_child);
    drop(connect_to(&addr));
    {
        let mut s = login_admin(&addr, "admin-pw");
        for sql in [
            "CREATE TABLE t (id INT NOT NULL)",
            "INSERT INTO t VALUES (1)",
            "CREATE TABLE g (id INT NOT NULL)",
            "CREATE ROLE czr LOGIN PASSWORD 'czr-pw'",
            "GRANT INSERT, SELECT ON g TO czr",
        ] {
            send(&mut s, &build_query(sql));
            assert_eq!(read_frame(&mut s).op, Op::CommandComplete, "{sql}");
        }
    }
    let mut s = login_user(&addr, "czr", "czr-pw");
    // The engine sees the account the connection proved to be.
    send(
        &mut s,
        &build_query("SELECT has_table_privilege('g', 'INSERT')"),
    );
    let frames = drain_until_complete(&mut s);
    assert!(
        frames.iter().all(|f| f.op != Op::ErrorResponse),
        "{:?}",
        frames.iter().map(|f| f.op).collect::<Vec<_>>()
    );
    send(&mut s, &build_query("SELECT * FROM t"));
    let frames = drain_until_complete(&mut s);
    let err = frames
        .iter()
        .find(|f| f.op == Op::ErrorResponse)
        .map(|f| parse_error_response(f).unwrap());
    assert!(
        err.as_deref()
            .is_some_and(|m| m.ends_with("permission denied for table t")),
        "{err:?}"
    );
    send(&mut s, &build_query("INSERT INTO g VALUES (5)"));
    let f = read_frame(&mut s);
    assert_eq!(
        f.op,
        Op::CommandComplete,
        "{:?}",
        parse_error_response(&f).ok()
    );
}
