//! 9.2.0 — a PL/pgSQL variable keeps the type it was declared with where
//! its value alone cannot say it, as on PostgreSQL 18.6: a timestamptz is
//! an instant read in the session's zone (an INSERT of one stored it nine
//! hours off in Asia/Tokyo), jsonb is not json, varchar is not text; and a
//! type spelled in several words (`double precision`) declares one.

use crate::e2e_copy_903::{ok, rows, run};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_variable_keeps_its_declared_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "SET TimeZone = 'Asia/Tokyo'");
    ok(&mut s, "CREATE TABLE t (ts timestamptz)");
    for (sql, want) in [
        (
            "DO $$ DECLARE a timestamptz := '2020-01-01 00:00:00+00'; b timestamp := '2020-01-01 00:00:00'; \
             BEGIN RAISE NOTICE '% % % %', pg_typeof(a), pg_typeof(b), a, b; END $$",
            &[
                "timestamp with time zone timestamp without time zone 2020-01-01 09:00:00+09 2020-01-01 00:00:00",
            ][..],
        ),
        (
            "DO $$ DECLARE a timestamptz := '2020-01-01 00:00:00+00'; BEGIN RAISE NOTICE '%', (SELECT a::text); END $$",
            &["2020-01-01 09:00:00+09"][..],
        ),
        (
            "DO $$ DECLARE j jsonb := '{\"b\":1, \"a\":2}'; k json := '{\"b\":1, \"a\":2}'; \
             BEGIN RAISE NOTICE '% % % %', pg_typeof(j), pg_typeof(k), j, k; RAISE NOTICE '%', j ? 'a'; END $$",
            &["jsonb json {\"a\": 2, \"b\": 1} {\"b\":1, \"a\":2}", "t"][..],
        ),
        (
            "DO $$ DECLARE v varchar(5) := 'ab'; c char(4) := 'ab'; \
             BEGIN RAISE NOTICE '% % [%] %', pg_typeof(v), pg_typeof(c), c, length(c || 'x'); END $$",
            &["character varying character [ab  ] 3"][..],
        ),
        (
            "DO $$ DECLARE d double precision := 1.5; z time with time zone := '10:00+02'; \
             BEGIN RAISE NOTICE '% % %', pg_typeof(d), d, pg_typeof(z); END $$",
            &["double precision 1.5 time with time zone"][..],
        ),
        (
            "DO $$ DECLARE a timestamptz := '2020-01-01 00:00:00+00'; BEGIN INSERT INTO t VALUES (a); END $$",
            &[][..],
        ),
    ] {
        let r = run(&mut s, sql, "");
        assert!(r.error.is_none(), "{sql}: {:?}", r.error);
        assert_eq!(r.notices, want, "{sql}");
    }
    assert_eq!(rows(&mut s, "SELECT ts FROM t"), "2020-01-01 09:00:00+09\n");
    child.kill().unwrap();
    child.wait().unwrap();
}
