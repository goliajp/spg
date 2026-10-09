//! 9.2.0 — the prefix operators `|/` (square root) and `||/` (cube root).
//!
//! Both were syntax errors. They take double precision and bind below
//! `+` and `*`, as PostgreSQL's other prefix operators do: `|/ 4 + 1` is
//! the root of 5. A `/*` right after `||` still opens a comment. Expected
//! values are PostgreSQL 18.6's.

use crate::common;
use crate::e2e_error_position_900::{open, refused};
use crate::e2e_table_locks_920::ok;

#[test]
fn square_and_cube_root_operators() {
    let dir = common::tmp_base().join(format!("spg-e2e-roots-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for (sql, want) in [
        ("SELECT |/ 25.0, |/ 16, ||/ 8", "5|4|2"),
        (
            "SELECT pg_typeof(|/ 16), pg_typeof(||/ 27.0)",
            "double precision|double precision",
        ),
        ("SELECT 2 * |/ 9, - |/ 4, |/ @ -16", "6|-2|4"),
        ("SELECT |/ 4 + 1", "2.23606797749979"),
        ("SELECT |/ 4 = 2, |/ 2 * 8", "t|4"),
        ("SELECT |/ '16'", "4"),
        ("SELECT 'a'||/* c */'b', 'a' ||/**/ 'b'", "ab|ab"),
        ("SELECT 1|/* c */2", "3"),
        ("SELECT '|/'::regoper, '||/'::regoper", "|/|||/"),
        (
            "SELECT oprname, oprkind, oprleft, oprright, oprresult, oprcode \
             FROM pg_operator WHERE oid IN (596, 597) ORDER BY 1",
            "|/|l|0|701|701|dsqrt",
        ),
    ] {
        assert_eq!(ok(&mut s, sql)[0], want, "{sql}");
    }
    assert_eq!(
        ok(
            &mut s,
            "SELECT oprname, oprcode FROM pg_operator WHERE oid = 597"
        ),
        ["||/|dcbrt"]
    );
    let (code, msg, _) = refused(&mut s, "SELECT |/ -1");
    assert_eq!(
        (code.as_str(), msg.as_str()),
        ("2201F", "cannot take square root of a negative number")
    );
}
