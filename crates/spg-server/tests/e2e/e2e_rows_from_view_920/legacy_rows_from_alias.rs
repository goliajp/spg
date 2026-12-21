//! The pure WAL fixture comes from the published `goliakk/spg:9.1.0` image:
//!
//! ```sql
//! CREATE VIEW old_bare AS SELECT * FROM ROWS FROM (generate_series(1, 2)) AS r;
//! CREATE VIEW old_ord AS SELECT * FROM ROWS FROM (generate_series(1, 2)) WITH ORDINALITY AS r;
//! CREATE VIEW old_star AS SELECT r.* FROM ROWS FROM (generate_series(1, 2)) WITH ORDINALITY AS r;
//! CREATE VIEW old_named AS SELECT r.generate_series AS g, r.ordinality AS n
//!     FROM ROWS FROM (generate_series(1, 2)) WITH ORDINALITY AS r;
//! CREATE VIEW old_explicit AS SELECT *
//!     FROM ROWS FROM (generate_series(1, 2)) WITH ORDINALITY AS r(g,n);
//! ```
//!
//! 9.1.0 acknowledged all five CREATEs, then returned 42P01 on reads in the
//! original process. The expectations here come from recovery on the
//! development baseline and apply to these stored definitions.

use std::net::TcpStream;
use std::path::Path;

use crate::common::ChildGuard;
use crate::e2e_comments_920::copy_dir;
use crate::e2e_table_locks_920::{connect, ok, spawn, unique_dir};

fn assert_legacy_views(session: &mut TcpStream, phase: &str) {
    assert_eq!(
        ok(
            session,
            "SELECT table_name, column_name, data_type FROM information_schema.columns \
             WHERE table_schema = 'public' \
               AND table_name IN ('old_bare', 'old_explicit', 'old_named', 'old_ord', 'old_star') \
             ORDER BY table_name, ordinal_position"
        ),
        [
            "old_bare|generate_series|integer",
            "old_explicit|g|integer",
            "old_explicit|n|bigint",
            "old_named|g|integer",
            "old_named|n|bigint",
            "old_ord|generate_series|integer",
            "old_ord|ordinality|bigint",
            "old_star|generate_series|integer",
            "old_star|ordinality|bigint",
        ],
        "{phase}: view columns"
    );
    let sql = "SELECT v.generate_series FROM public.old_bare AS v ORDER BY 1";
    assert_eq!(ok(session, sql), ["1", "2"], "{phase}: {sql}");
    for sql in [
        "SELECT v.generate_series, v.ordinality FROM public.old_ord AS v ORDER BY 1",
        "SELECT v.generate_series, v.ordinality FROM public.old_star AS v ORDER BY 1",
        "SELECT v.g, v.n FROM public.old_named AS v ORDER BY 1",
        "SELECT v.g, v.n FROM public.old_explicit AS v ORDER BY 1",
    ] {
        assert_eq!(ok(session, sql), ["1|1", "2|2"], "{phase}: {sql}");
    }
}

#[test]
fn legacy_rows_from_alias_views_survive_wal_replay_and_checkpoint() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution/910-wal-rows-from-alias");
    let dir = unique_dir();
    copy_dir(&fixture, &dir);
    let snapshot = dir.join("d.spgdb");
    assert!(
        !snapshot.exists(),
        "the first boot must read from WAL alone"
    );
    {
        let (child, addr) = spawn(&dir);
        let _child = ChildGuard(child);
        let mut session = connect(&addr);
        assert_legacy_views(&mut session, "WAL replay");
        ok(&mut session, "CHECKPOINT");
    }
    assert!(snapshot.is_file(), "checkpoint snapshot missing");
    let (child, addr) = spawn(&dir);
    let _child = ChildGuard(child);
    assert_legacy_views(&mut connect(&addr), "checkpoint reopen");
}
