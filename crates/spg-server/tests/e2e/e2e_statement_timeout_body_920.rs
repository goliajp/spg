//! 9.2.0 — `statement_timeout` cancels a statement wherever its time runs
//! out, and the statement is undone, as in PostgreSQL 18.6: a `pg_sleep`
//! inside a DO block or an INSERT, a PL/pgSQL loop that never ends, and
//! the SQL a body runs. The sleep was served after the statement had run,
//! so the error came with the statement's writes kept; a loop ran into its
//! iteration budget instead. A COMMIT before the timeout keeps its work,
//! and only `WHEN query_canceled` catches the cancel, after which the
//! statement runs on without a time limit, as PostgreSQL's timeout fires
//! once; the next statement it ran timed out again. The answers are
//! PostgreSQL's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

const TIMEOUT: &str = "ERROR:  57014: canceling statement due to statement timeout";

#[test]
fn a_statement_out_of_time_is_cancelled_and_undone() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    check(
        &mut s,
        &[
            ("CREATE TABLE t (a int)", ""),
            ("SET statement_timeout = 300", ""),
            (
                "DO $$ BEGIN INSERT INTO t VALUES (31); PERFORM pg_sleep(1); \
                 INSERT INTO t VALUES (32); END $$",
                TIMEOUT,
            ),
            ("INSERT INTO t SELECT 41 FROM pg_sleep(1)", TIMEOUT),
            ("SELECT pg_sleep(1)", TIMEOUT),
            (
                "DO $$ DECLARE n bigint := 0; BEGIN INSERT INTO t VALUES (51); \
                 LOOP n := n + 1; END LOOP; END $$",
                TIMEOUT,
            ),
            (
                "DO $$ DECLARE n bigint := 0; BEGIN INSERT INTO t VALUES (52); \
                 WHILE true LOOP n := n + 1; END LOOP; END $$",
                TIMEOUT,
            ),
            // a loop that ends, but not in time: PostgreSQL's takes longer than 5 ms too
            ("SET statement_timeout = 5", ""),
            (
                "DO $$ DECLARE n bigint := 0; BEGIN INSERT INTO t VALUES (53); \
                 FOR i IN 1..900000 LOOP n := n + i; END LOOP; END $$",
                TIMEOUT,
            ),
            ("SET statement_timeout = 300", ""),
            // a statement the body runs that takes longer than the time left
            ("SET statement_timeout = 50", ""),
            (
                "DO $$ BEGIN INSERT INTO t VALUES (81); \
                 PERFORM count(*) FROM generate_series(1, 3000000); END $$",
                TIMEOUT,
            ),
            ("SET statement_timeout = 300", ""),
            (
                "DO $$ BEGIN INSERT INTO t VALUES (61); COMMIT; PERFORM pg_sleep(1); \
                 INSERT INTO t VALUES (62); END $$",
                TIMEOUT,
            ),
            (
                "DO $$ BEGIN PERFORM pg_sleep(1); EXCEPTION WHEN others THEN \
                 INSERT INTO t VALUES (71); END $$",
                TIMEOUT,
            ),
            (
                "DO $$ BEGIN PERFORM pg_sleep(1); EXCEPTION WHEN query_canceled THEN \
                 INSERT INTO t VALUES (72); END $$",
                "",
            ),
            // the timeout fires once: what runs after it is caught has no time limit
            (
                "DO $$ BEGIN PERFORM pg_sleep(1); EXCEPTION WHEN query_canceled THEN \
                 PERFORM pg_sleep(0.6); INSERT INTO t VALUES (73); END $$",
                "",
            ),
            (
                "DO $$ BEGIN BEGIN PERFORM pg_sleep(1); EXCEPTION WHEN query_canceled THEN \
                 NULL; END; PERFORM pg_sleep(0.6); INSERT INTO t VALUES (74); END $$",
                "",
            ),
            (
                "DO $$ DECLARE n bigint := 0; BEGIN BEGIN LOOP n := n + 1; END LOOP; \
                 EXCEPTION WHEN query_canceled THEN NULL; END; PERFORM pg_sleep(0.6); \
                 INSERT INTO t VALUES (75); END $$",
                "",
            ),
            ("SET statement_timeout = 50", ""),
            (
                "DO $$ BEGIN BEGIN PERFORM count(*) FROM generate_series(1, 30000000); \
                 EXCEPTION WHEN query_canceled THEN NULL; END; INSERT INTO t VALUES (76); END $$",
                "",
            ),
            (
                "DO $$ BEGIN PERFORM count(*) FROM generate_series(1, 30000000); \
                 EXCEPTION WHEN others THEN INSERT INTO t VALUES (77); END $$",
                TIMEOUT,
            ),
            ("SET statement_timeout = 300", ""),
            ("SELECT pg_sleep(0.1)", ""),
            ("RESET statement_timeout", ""),
            (
                "SELECT string_agg(a::text, ',' ORDER BY a) FROM t",
                "61,72,73,74,75,76",
            ),
        ],
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
