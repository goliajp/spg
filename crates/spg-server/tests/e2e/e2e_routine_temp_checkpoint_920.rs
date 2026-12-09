//! 9.2.0 — the end of a session takes the routines reading its temporary
//! table, with what depends on them, and recovery takes them again: also
//! when a checkpoint falls between the session's CREATE TEMP TABLE and
//! its end, so the image holds the routines and the log holds no CREATE
//! TEMP TABLE before the session's end.

use crate::e2e_drop_column_920::{one, reconnect, start};
use crate::e2e_table_locks_920::{ok, unique_dir};
use std::io::Write;
use std::net::TcpStream;
use std::time::Duration;

/// The routines, relations and default the session's end decides.
const CATALOG: &str = "SELECT coalesce((SELECT string_agg(proname, ',' ORDER BY proname) \
     FROM pg_proc WHERE proname IN ('tf', 'tu', 'sf', 'ag', 'keep')), '') || '|' || \
     coalesce((SELECT string_agg(relname, ',' ORDER BY relname) FROM pg_class \
     WHERE relname IN ('tv', 'td')), '') || '|' || \
     coalesce((SELECT column_default FROM information_schema.columns \
     WHERE table_name = 'td' AND column_name = 'b'), 'none')";

const MADE: &[&str] = &[
    "CREATE FUNCTION tf() RETURNS bigint LANGUAGE sql RETURN (SELECT count(*) FROM tt)",
    "CREATE FUNCTION tu() RETURNS bigint LANGUAGE sql RETURN (SELECT tf() + 1)",
    "CREATE VIEW tv AS SELECT tu() AS n",
    "ALTER TABLE td ALTER COLUMN b SET DEFAULT tf()",
    "CREATE FUNCTION sf(bigint, int) RETURNS bigint LANGUAGE sql RETURN $1 + $2 + tf()",
    "CREATE AGGREGATE ag(int) (sfunc = sf, stype = bigint, initcond = '0')",
];

/// Close session `a` as a client does, with Terminate.
fn end(mut a: TcpStream) {
    a.write_all(&[b'X', 0, 0, 0, 4]).unwrap();
}

#[test]
fn a_checkpoint_inside_the_session_replays_its_end() {
    // the checkpoint right after the temporary table, or after the routines too
    for after_routines in [false, true] {
        let dir = unique_dir();
        let (mut child, mut s) = start(&dir);
        ok(&mut s, "CREATE TABLE td (a int, b bigint)");
        ok(
            &mut s,
            "CREATE FUNCTION keep() RETURNS int LANGUAGE sql RETURN 1",
        );
        let mut a = reconnect(&dir);
        ok(&mut a, "CREATE TEMP TABLE tt (v int)");
        if !after_routines {
            ok(&mut s, "CHECKPOINT");
        }
        for sql in MADE {
            ok(&mut a, sql);
        }
        assert_eq!(one(&mut s, CATALOG), "ag,keep,sf,tf,tu|td,tv|tf()");
        if after_routines {
            ok(&mut s, "CHECKPOINT");
        }
        end(a);
        let gone = "SELECT count(*) FROM pg_proc WHERE proname = 'tf'";
        let mut tries = 0;
        while one(&mut s, gone) != "0" {
            tries += 1;
            assert!(tries < 400, "the session's end never took tf()");
            std::thread::sleep(Duration::from_millis(50));
        }
        let live = one(&mut s, CATALOG);
        assert_eq!(live, "keep|td|none");
        child.kill().unwrap();
        child.wait().unwrap();
        let (mut next, mut s) = start(&dir);
        assert_eq!(
            one(&mut s, CATALOG),
            live,
            "checkpoint after the routines: {after_routines}"
        );
        next.kill().unwrap();
        next.wait().unwrap();
    }
}
