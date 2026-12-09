//! 9.2.0 — a MERGE in a WITH clause whose target is written with its schema
//! (`WITH m AS (MERGE INTO public.r … RETURNING …)`) runs as PostgreSQL 18.6
//! runs it. SPG never bound the target of a MERGE inside WITH to its
//! relation, so `public.r` answered relation "public.r" does not exist, in a
//! client's statement and in a routine's body alike. The answers are
//! PostgreSQL's.

use crate::e2e_drop_column_920::start;
use crate::e2e_rule_select_rows_920::simple;
use crate::e2e_table_locks_920::unique_dir;

const CASES: [(&str, &str); 14] = [
    (
        "CREATE TABLE public.r (k text); INSERT INTO public.r VALUES ('a'), ('C')",
        "C CREATE TABLE\nC INSERT 0 2",
    ),
    (
        "WITH m AS (MERGE INTO public.r USING (SELECT 'C' AS x) d ON r.k = d.x \
         WHEN MATCHED THEN UPDATE SET k = 'm' RETURNING r.k) \
         INSERT INTO public.r SELECT k || '1' FROM m",
        "C INSERT 0 1",
    ),
    (
        "SELECT string_agg(k, ',' ORDER BY k) FROM r",
        "T string_agg:25\nD a,m,m1\nC SELECT 1",
    ),
    (
        "CREATE PROCEDURE q6() LANGUAGE sql BEGIN ATOMIC \
         WITH m AS (MERGE INTO public.r USING (SELECT 'm' AS x) d ON r.k = d.x \
         WHEN MATCHED THEN UPDATE SET k = 'n' RETURNING r.k) \
         INSERT INTO public.r SELECT k || '1' FROM m; END",
        "C CREATE PROCEDURE",
    ),
    ("CALL q6()", "C CALL"),
    (
        "SELECT string_agg(k, ',' ORDER BY k) FROM r",
        "T string_agg:25\nD a,m1,n,n1\nC SELECT 1",
    ),
    (
        "WITH m AS (MERGE INTO public.r USING (SELECT 'n' AS x) d ON r.k = d.x \
         WHEN MATCHED THEN UPDATE SET k = 'o' RETURNING merge_action(), r.k) \
         SELECT * FROM m",
        "T merge_action:25 k:25\nD UPDATE|o\nC SELECT 1",
    ),
    (
        "WITH m AS (MERGE INTO public.r USING (SELECT 'o' AS x) d ON r.k = d.x \
         WHEN MATCHED THEN DELETE RETURNING r.k) \
         DELETE FROM public.r WHERE k IN (SELECT k || '1' FROM m)",
        "C DELETE 0",
    ),
    (
        "CREATE SCHEMA s; CREATE TABLE s.q (id int, v text); \
         INSERT INTO s.q VALUES (1, 'a'), (2, 'b')",
        "C CREATE SCHEMA\nC CREATE TABLE\nC INSERT 0 2",
    ),
    ("SET search_path = ''", "C SET"),
    (
        "WITH m AS (MERGE INTO s.q USING (VALUES (2, 'z'), (3, 'w')) d(id, v) ON q.id = d.id \
         WHEN MATCHED THEN UPDATE SET v = d.v \
         WHEN NOT MATCHED THEN INSERT VALUES (d.id, d.v) \
         RETURNING merge_action() AS act, q.*) SELECT act, id, v FROM m ORDER BY id",
        "T act:25 id:23 v:25\nD UPDATE|2|z\nD INSERT|3|w\nC SELECT 2",
    ),
    (
        "SELECT string_agg(id || v, ',' ORDER BY id) FROM s.q",
        "T string_agg:25\nD 1a,2z,3w\nC SELECT 1",
    ),
    ("RESET search_path", "C RESET"),
    (
        "SELECT string_agg(k, ',' ORDER BY k) FROM r",
        "T string_agg:25\nD a,m1,n1\nC SELECT 1",
    ),
];

#[test]
fn a_merge_in_with_reaches_a_target_written_with_its_schema() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in CASES {
        assert_eq!(simple(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
