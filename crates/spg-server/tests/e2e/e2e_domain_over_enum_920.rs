//! 9.2.0 — a domain declared over an enum takes only the enum's labels,
//! sorts in the enum's order, reports the enum as its base type and is a
//! dependent of it, as on PostgreSQL. Any text was accepted and stored,
//! sorted as text, and `DROP TYPE` left the domain behind. Expected values
//! are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

const BOGUS: &str = "22P02 invalid input value for enum cze: \"bogus\"";

#[test]
fn a_domain_over_an_enum_is_that_enum() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE cze AS ENUM ('zeta', 'alpha', 'mid')",
        "CREATE DOMAIN czd AS cze",
        "CREATE DOMAIN czd2 AS czd",
        "CREATE TABLE czt (v czd, w czd2)",
        "INSERT INTO czt VALUES ('zeta', 'zeta'), ('alpha', 'alpha'), ('mid', 'zeta')",
    ] {
        ok(&mut s, sql);
    }
    for sql in [
        "INSERT INTO czt VALUES ('bogus', NULL)",
        "INSERT INTO czt VALUES (NULL, 'bogus')",
        "UPDATE czt SET v = 'bogus'",
    ] {
        assert_eq!(err(&mut s, sql), BOGUS, "{sql}");
    }
    assert_eq!(
        err(&mut s, "SELECT 'nope'::czd"),
        "22P02 invalid input value for enum cze: \"nope\""
    );
    for (sql, want) in [
        (
            "SELECT string_agg(v::text, ' ' ORDER BY v) FROM czt",
            "zeta alpha mid",
        ),
        (
            "SELECT typbasetype::regtype FROM pg_type WHERE typname = 'czd'",
            "cze",
        ),
        (
            "SELECT typbasetype::regtype FROM pg_type WHERE typname = 'czd2'",
            "czd",
        ),
        ("SELECT pg_typeof('alpha'::czd)::text", "czd"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    assert_eq!(
        ok(&mut s, "SELECT v FROM czt ORDER BY v"),
        ["zeta", "alpha", "mid"]
    );
    assert_eq!(
        err_detail(&mut s, "DROP TYPE cze"),
        (
            "2BP01 cannot drop type cze because other objects depend on it".into(),
            "type czd depends on type cze\n\
             type czd2 depends on type czd\n\
             column w of table czt depends on type czd2\n\
             column v of table czt depends on type czd"
                .into()
        )
    );
    ok(&mut s, "DROP TYPE cze CASCADE");
    assert_eq!(
        one(
            &mut s,
            "SELECT count(*) FROM pg_type WHERE typname IN ('czd', 'czd2')"
        ),
        "0"
    );
    let _ = child.kill();
}
