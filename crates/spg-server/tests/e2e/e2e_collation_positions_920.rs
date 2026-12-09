//! 9.2.0 — where a collation conflict is reported, and its hint, as
//! PostgreSQL 18.6 reports them: two explicit collations at the second
//! COLLATE keyword, two implicit ones at the second operand that brought
//! one, and a conflict a comparison meets on a row with no position.

use crate::common;
use crate::e2e_error_position_900::{field, open, query, run};

/// `(SQLSTATE, position, hint)` of the error `sql` is refused with.
fn refusal(s: &mut std::net::TcpStream, sql: &str) -> (String, Option<String>, Option<String>) {
    let msgs = query(s, sql);
    let e = msgs
        .iter()
        .find(|m| m.ty == b'E')
        .unwrap_or_else(|| panic!("{sql}: answered instead of refusing"));
    (
        field(&e.body, b'C').unwrap_or_default(),
        field(&e.body, b'P'),
        field(&e.body, b'H'),
    )
}

/// The 1-based position of the `nth` occurrence of `needle` in `sql`.
fn nth_at(sql: &str, needle: &str, nth: usize) -> String {
    let (at, _) = sql
        .match_indices(needle)
        .nth(nth)
        .expect("needle in the statement");
    (at + 1).to_string()
}

#[test]
fn collation_conflicts_point_where_postgres_points() {
    let dir = common::tmp_base().join(format!("spg-e2e-collpos-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(
        &mut s,
        "CREATE TABLE t (a text COLLATE \"C\", b text COLLATE \"POSIX\")",
    );
    run(&mut s, "INSERT INTO t VALUES ('x', 'y')");
    let explicit = [
        (
            "SELECT 'x' COLLATE \"C\" < 'y' COLLATE \"POSIX\"",
            "COLLATE \"POSIX\"",
            0,
        ),
        (
            "SELECT 1 ORDER BY 'x' COLLATE \"C\" || 'y' COLLATE \"POSIX\"",
            "COLLATE \"POSIX\"",
            0,
        ),
        (
            "SELECT a COLLATE \"C\" FROM t UNION SELECT b COLLATE \"POSIX\" FROM t",
            "COLLATE",
            1,
        ),
        (
            "CREATE TABLE t2 (a text, CHECK (a COLLATE \"C\" < 'z' COLLATE \"POSIX\"))",
            "COLLATE",
            1,
        ),
    ];
    for (sql, needle, nth) in explicit {
        let (code, pos, hint) = refusal(&mut s, sql);
        assert_eq!(code, "42P21", "{sql}");
        assert_eq!(pos, Some(nth_at(sql, needle, nth)), "{sql}");
        assert_eq!(hint, None, "{sql}");
    }
    let implicit = [
        ("SELECT * FROM t ORDER BY a || b", "b", 0),
        ("SELECT a, b FROM t UNION SELECT b, a FROM t", "b", 1),
        ("SELECT a || b FROM t GROUP BY 1", "b", 0),
        (
            "SELECT string_agg(a || b, ',' ORDER BY a || b) FROM t",
            "b",
            0,
        ),
        (
            "SELECT row_number() OVER (PARTITION BY a || b) FROM t",
            "b",
            1,
        ),
    ];
    for (sql, needle, nth) in implicit {
        let (code, pos, hint) = refusal(&mut s, sql);
        assert_eq!(code, "42P21", "{sql}");
        assert_eq!(pos, Some(nth_at(sql, needle, nth)), "{sql}");
        assert_eq!(
            hint.as_deref(),
            Some(
                "You can choose the collation by applying the COLLATE clause to one or both \
                 expressions."
            ),
            "{sql}"
        );
    }
    let (code, pos, hint) = refusal(&mut s, "SELECT a < b FROM t");
    assert_eq!(code, "42P22");
    assert_eq!(pos, None);
    assert_eq!(
        hint.as_deref(),
        Some("Use the COLLATE clause to set the collation explicitly.")
    );
}

/// An explicit collation settles a comparison two implicit ones conflict
/// in, and BETWEEN's lower bound takes no COLLATE (a syntax error there).
#[test]
fn an_explicit_collation_settles_an_implicit_conflict() {
    let dir = common::tmp_base().join(format!("spg-e2e-collsettle-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(
        &mut s,
        "CREATE TABLE t (a text COLLATE \"C\", b text COLLATE \"POSIX\", c text)",
    );
    run(&mut s, "INSERT INTO t VALUES ('x', 'y', 'z')");
    for sql in [
        "SELECT (a || b) < (c COLLATE \"C\") FROM t",
        "SELECT (c COLLATE \"POSIX\") > a || b FROM t",
        "SELECT * FROM t WHERE a || b = c COLLATE \"C\"",
    ] {
        run(&mut s, sql);
    }
    let sql = "SELECT * FROM t WHERE c COLLATE \"C\" BETWEEN b COLLATE \"POSIX\" AND 'z'";
    let e = query(&mut s, sql)
        .into_iter()
        .find(|m| m.ty == b'E')
        .expect("refused");
    assert_eq!(field(&e.body, b'C').as_deref(), Some("42601"));
    assert_eq!(
        field(&e.body, b'M').as_deref(),
        Some("syntax error at or near \"COLLATE\"")
    );
    assert_eq!(field(&e.body, b'P'), Some(nth_at(sql, "COLLATE", 1)));
    run(
        &mut s,
        "SELECT * FROM t WHERE c BETWEEN (b COLLATE \"POSIX\") AND 'z' COLLATE \"POSIX\"",
    );
}
