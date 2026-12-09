//! 9.2.0 — a literal its cast refuses is the one the caret goes under when
//! another literal reads the same text (`VALUES ($1, 'abc', 'abc'::int)`),
//! over both protocols, as PostgreSQL 18.6 places it.

use crate::common;
use crate::e2e_error_position_900::{open, refused, refused_at_parse, run};

/// The 1-based position of the last `needle` in `sql`.
fn last(sql: &str, needle: &str) -> String {
    (sql.rfind(needle).expect("needle in the statement") + 1).to_string()
}

#[test]
fn the_caret_goes_under_the_literal_the_cast_refuses() {
    let dir = common::tmp_base().join(format!("spg-e2e-castcaret-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(&mut s, "CREATE TABLE t (a int, b text, c int)");
    for (sql, code) in [
        ("VALUES (1, 'abc', 'abc'::int)", "22P02"),
        ("SELECT 'abc', CAST('abc' AS int)", "22P02"),
        ("SELECT 'abc'::text, 'abc'::int", "22P02"),
        ("SELECT 'abc', 'abc'::pg_catalog.int4", "22P02"),
        ("SELECT 'abc', ('abc')::integer", "22P02"),
        ("SELECT 'abc', 'abc'::date", "22007"),
        (
            "SELECT * FROM t WHERE b = 'abc' AND a = 'abc'::int",
            "22P02",
        ),
    ] {
        let (got, _, pos) = refused(&mut s, sql);
        assert_eq!(
            (got.as_str(), pos),
            (code, Some(last(sql, "'abc'"))),
            "{sql}"
        );
    }
    let sql = "VALUES ($1, 'abc', 'abc'::int)";
    assert_eq!(
        refused_at_parse(&mut s, sql),
        ("22P02".to_string(), Some(last(sql, "'abc'"))),
        "{sql}"
    );
    // converted from text when it runs: no position, as on PostgreSQL
    let (_, _, pos) = refused(&mut s, "VALUES (1, 'abc', 'abc'::text::int)");
    assert_eq!(pos, None);
}
