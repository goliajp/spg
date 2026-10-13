//! 9.2.0 — two answers C71da left: `max` and `min` of a domain over an
//! enum are refused, as PostgreSQL 18.6 refuses them (its min and max take
//! `anyenum`, which a domain does not match), where SPG answered by the
//! enum; and `DISTINCT ON (v::text)` over a text `v` matches `ORDER BY v`,
//! a cast to the type an operand already has being the operand itself.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_domain_over_an_enum_has_no_extremes() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE mood AS ENUM ('sad', 'ok', 'happy')",
        "CREATE DOMAIN md AS mood",
        "CREATE TABLE td (d md, m mood, v text)",
        "INSERT INTO td VALUES ('happy', 'happy', 'x'), ('sad', 'sad', 'y'), ('ok', 'ok', 'x')",
        "CREATE DOMAIN ti AS int",
        "CREATE TABLE tti (x ti)",
        "INSERT INTO tti VALUES (3), (5)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, f) in [
        ("SELECT max(d) FROM td", "max"),
        ("SELECT min(d) FROM td", "min"),
        ("SELECT max(d) OVER () FROM td LIMIT 1", "max"),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some("42883"), "{sql}");
        let missing = format!("function {f}(md) does not exist");
        assert_eq!(field(&e.body, b'M'), Some(missing), "{sql}");
        let hint = "No function matches the given name and argument types. \
                    You might need to add explicit type casts.";
        assert_eq!(field(&e.body, b'H').as_deref(), Some(hint), "{sql}");
        assert_eq!(field(&e.body, b'P').as_deref(), Some("8"), "{sql}");
    }
    for (sql, want) in [
        ("SELECT max(d::mood), min(d::mood) FROM td", "happy|sad\n"),
        ("SELECT max(m), min(m) FROM td", "happy|sad\n"),
        ("SELECT max(x), sum(x) FROM tti", "5|8\n"),
        (
            "SELECT DISTINCT ON (v::text) v, m FROM td ORDER BY 1, 2",
            "x|ok\ny|sad\n",
        ),
        (
            "SELECT DISTINCT ON (v::text) v FROM td ORDER BY v",
            "x\ny\n",
        ),
        (
            "SELECT DISTINCT ON (v) v FROM td ORDER BY v::text",
            "x\ny\n",
        ),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
