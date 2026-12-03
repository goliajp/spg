//! 9.2.0 — where a bare name that is a column of some level was read as the
//! whole row of the item it is also the name of, beyond a plain SELECT: the
//! sources of an UPDATE or DELETE, a MERGE, a cursor, a system column; and a
//! name in an ON that its place does not see. Every answer measured on
//! PostgreSQL 18.6.

use crate::e2e_error_position_900::run;
use crate::e2e_whole_row_calls_920::{answers, namesakes, refuse};

const AMBIGUOUS: (&str, &str) = ("42702", "column reference \"b\" is ambiguous");
const MISSING: (&str, &str) = ("42703", "column \"b\" does not exist");

#[test]
fn a_subquery_of_a_joined_write_reads_the_columns_of_its_sources() {
    let (_child, mut s, dir) = namesakes();
    run(&mut s, "CREATE TABLE sa.n (a int, c text)");
    run(&mut s, "INSERT INTO sa.n VALUES (77, 'in')");
    answers(
        &mut s,
        &[
            (
                "UPDATE nr SET c = (SELECT upper(b) FROM nr b) FROM nq b WHERE b.a = 1 RETURNING c",
                "X",
            ),
            // what RETURNING reads of the source is the row joined before the write
            (
                "UPDATE nq SET b = 'w' FROM nr n WHERE (SELECT nq.b || n.a FROM sa.n) = 'x77' \
                 RETURNING n.a || (SELECT nq.b || n.c FROM sa.n)",
                "2win",
            ),
            (
                "UPDATE nr SET c = 'z' FROM nq b \
                 WHERE EXISTS (SELECT 1 FROM nr b WHERE b = 'w') RETURNING (SELECT b FROM nr b)",
                "w",
            ),
            // a source that is a query does not see the target
            (
                "UPDATE nq SET a = 5 FROM (SELECT b::text AS k FROM nr b) q RETURNING q.k",
                "(2,z)",
            ),
            (
                "UPDATE nq SET b = (SELECT z.k FROM (SELECT upper(b) AS k FROM nr b) z) RETURNING b",
                "W",
            ),
            (
                "DELETE FROM nr USING nq b WHERE (SELECT upper(b) FROM nr b) = 'W' \
                 RETURNING (SELECT lower(b) FROM sa.n)",
                "w",
            ),
        ],
    );
    for sql in [
        "UPDATE nq SET b = (SELECT upper(b) FROM nr b) FROM nq z",
        "UPDATE nq SET a = 1 FROM (SELECT 'X' b) b WHERE upper(b) = 'X'",
    ] {
        refuse(&mut s, sql, AMBIGUOUS);
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_merge_names_its_source_bare_and_reads_the_rows_its_clause_has() {
    let (_child, mut s, dir) = namesakes();
    run(&mut s, "CREATE TABLE sa.n (a int, c text)");
    run(&mut s, "INSERT INTO sa.n VALUES (77, 'in')");
    run(&mut s, "CREATE TABLE ins (v text)");
    answers(
        &mut s,
        &[
            (
                "MERGE INTO ins USING sa.n ON false \
                 WHEN NOT MATCHED THEN INSERT VALUES (n.c) RETURNING ins.v || n.a",
                "in77",
            ),
            (
                "MERGE INTO ins USING sa.n ON false \
                 WHEN NOT MATCHED THEN INSERT VALUES (sa.n.c || 2) RETURNING ins.v",
                "in2",
            ),
        ],
    );
    for (sql, want) in [
        (
            "MERGE INTO nq USING nr ON false WHEN NOT MATCHED THEN INSERT VALUES (9, b)",
            MISSING,
        ),
        (
            "MERGE INTO nq USING nr ON false WHEN NOT MATCHED THEN INSERT VALUES (9, (SELECT b))",
            MISSING,
        ),
        // before any row is read
        (
            "MERGE INTO ins USING nq ON true WHEN NOT MATCHED BY SOURCE THEN UPDATE SET v = b",
            MISSING,
        ),
        (
            "MERGE INTO nq USING nq s ON false WHEN MATCHED \
             THEN UPDATE SET b = (SELECT upper(b) FROM nr b)",
            AMBIGUOUS,
        ),
    ] {
        refuse(&mut s, sql, want);
    }
    run(&mut s, "CREATE TABLE up (k int PRIMARY KEY, b text)");
    let sql = "INSERT INTO up VALUES (1, 'r') \
               ON CONFLICT (k) DO UPDATE SET b = (SELECT upper(b) FROM nr b)";
    refuse(&mut s, sql, AMBIGUOUS);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_name_its_on_does_not_see_is_refused() {
    let (_child, mut s, dir) = namesakes();
    let missing = "missing FROM-clause entry for table \"z\"";
    for (sql, want) in [
        (
            "SELECT count(*) FROM nr x JOIN nr y ON b = 'x' JOIN nq z ON true",
            MISSING,
        ),
        (
            "SELECT count(*) FROM nr x JOIN nr y ON b IS NULL JOIN nq b ON true",
            MISSING,
        ),
        (
            "SELECT count(*) FROM nq x, nr y JOIN nr z ON b = 'x'",
            MISSING,
        ),
        (
            "SELECT count(*) FROM nr x JOIN nr y ON z.b = 'x' JOIN nq z ON true",
            ("42P01", missing),
        ),
        (
            "SELECT count(*) FROM nr x, nr y JOIN nr z ON x.a = y.a",
            (
                "42P01",
                "invalid reference to FROM-clause entry for table \"x\"",
            ),
        ),
        // the row of an item it does see
        (
            "SELECT count(*) FROM nr b JOIN nr y ON upper(b) = 'X' JOIN nq z ON true",
            ("42883", "function upper(nr) does not exist"),
        ),
    ] {
        refuse(&mut s, sql, want);
    }
    answers(
        &mut s,
        &[
            (
                "SELECT count(*) FROM nr b JOIN nr y ON b IS NOT NULL JOIN nq z ON true",
                "1",
            ),
            (
                "SELECT count(*) FROM nr x JOIN nr y ON true JOIN nq w ON b = 'x' AND w.b = b",
                "1",
            ),
        ],
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_cursor_a_system_column_and_a_stored_query_read_columns_first() {
    let (_child, mut s, dir) = namesakes();
    run(&mut s, "BEGIN");
    let query = "SELECT (SELECT upper(b) FROM nr b) AS k FROM nq b";
    run(&mut s, &format!("DECLARE cu CURSOR FOR {query}"));
    answers(&mut s, &[("FETCH ALL FROM cu", "X")]);
    run(&mut s, "COMMIT");
    run(&mut s, &format!("CREATE MATERIALIZED VIEW mv AS {query}"));
    answers(
        &mut s,
        &[
            ("SELECT k FROM mv", "X"),
            (
                "SELECT pg_get_viewdef('mv'::regclass) LIKE '%SELECT upper(b.b) AS upper%FROM nr b_1%'",
                "t",
            ),
            ("SELECT (SELECT ctid) FROM nr ctid", "(0,1)"),
            // RECURSIVE, a name after it is seen too
            (
                "WITH RECURSIVE w AS (SELECT * FROM nr), nr AS (SELECT 'k'::text AS b) TABLE w",
                "k",
            ),
            (
                "SELECT (SELECT pg_typeof(ctid) FROM (SELECT 1 q) z) FROM nq ctid",
                "tid",
            ),
        ],
    );
    std::fs::remove_dir_all(&dir).ok();
}
