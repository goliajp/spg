//! 9.2.0 — three refusals in PostgreSQL 18.6's words, with its caret.
//!
//! An aggregate as a GROUP BY key (written there, or reached by an ordinal
//! or an output alias) was grouped by where PostgreSQL refuses it: `SELECT
//! count(*) FROM g GROUP BY 1` answered rows. `'x'::double precision` said
//! `cannot parse "x" as float`, and a malformed array literal had no caret.

use crate::common;
use crate::e2e_error_position_900::{at, open, refused, run};

#[test]
fn refusals_read_and_point_as_postgresql_does() {
    let dir = common::tmp_base().join(format!("spg-e2e-error-wording-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(&mut s, "CREATE TABLE g (a int, b int)");
    let grouped = "aggregate functions are not allowed in GROUP BY";
    for (sql, code, msg, needle) in [
        (
            "SELECT count(*) FROM g GROUP BY 1",
            "42803",
            grouped,
            "count",
        ),
        (
            "SELECT a, sum(b) FROM g GROUP BY 2",
            "42803",
            grouped,
            "sum",
        ),
        (
            "SELECT a, sum(b) AS s FROM g GROUP BY s",
            "42803",
            grouped,
            "sum",
        ),
        (
            "SELECT a FROM g GROUP BY count(*)",
            "42803",
            grouped,
            "count",
        ),
        (
            "SELECT a FROM g GROUP BY a + sum(b)",
            "42803",
            grouped,
            "sum",
        ),
        // the GROUP BY's own aggregate before the select list's
        (
            "SELECT count(*) FROM g GROUP BY sum(b)",
            "42803",
            grouped,
            "sum",
        ),
        (
            "SELECT 'x'::double precision",
            "22P02",
            "invalid input syntax for type double precision: \"x\"",
            "'x'",
        ),
        (
            "SELECT coalesce(NULL::int[], 'NULL')",
            "22P02",
            "malformed array literal: \"NULL\"",
            "'NULL'",
        ),
        (
            "SELECT '{1,2'::int[]",
            "22P02",
            "malformed array literal: \"{1,2\"",
            "'{1,2'",
        ),
    ] {
        let (got_code, got_msg, pos) = refused(&mut s, sql);
        assert_eq!((got_code.as_str(), got_msg.as_str()), (code, msg), "{sql}");
        assert_eq!(pos, Some(at(sql, needle)), "{sql}");
    }
}
