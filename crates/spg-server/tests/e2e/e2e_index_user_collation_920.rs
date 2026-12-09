//! 9.2.0 — an index key may name a collation `CREATE COLLATION` made
//! (`CREATE INDEX ON t (a COLLATE s.c)`), as on PostgreSQL 18.6: the index
//! orders and compares its keys by that collation, pg_get_indexdef and
//! pg_indexes name it, a rename of the collation or of its schema is
//! followed, DROP COLLATION is refused while an index names it (2BP01)
//! and with CASCADE drops the index, and all of it survives a restart.
//! SPG refused every such key. The answers are PostgreSQL's.

use crate::e2e_drop_column_920::{across_restarts, start};
use crate::e2e_rule_select_rows_920::simple;
use crate::e2e_table_locks_920::unique_dir;

const DEFS: &str = "SELECT string_agg(indexdef, ' | ' ORDER BY indexname) FROM pg_indexes \
                    WHERE tablename = 't'";

const CASES: [(&str, &str); 19] = [
    (
        "CREATE SCHEMA s; CREATE COLLATION s.c (provider = icu, locale = 'und'); \
         CREATE COLLATION s.cc (locale = 'C'); CREATE TABLE t (a text, b text); \
         INSERT INTO t VALUES ('b', 'x'), ('A', 'y'), ('a', 'z'), ('B', 'w'), ('_x', 'v')",
        "C CREATE SCHEMA\nC CREATE COLLATION\nC CREATE COLLATION\nC CREATE TABLE\nC INSERT 0 5",
    ),
    ("CREATE INDEX ti1 ON t (a COLLATE s.c)", "C CREATE INDEX"),
    (
        "CREATE INDEX ti2 ON t (a COLLATE s.cc, b)",
        "C CREATE INDEX",
    ),
    (
        "CREATE UNIQUE INDEX ti3 ON t (b COLLATE s.cc DESC)",
        "C CREATE INDEX",
    ),
    (
        DEFS,
        "T string_agg:25\nD CREATE INDEX ti1 ON public.t USING btree (a COLLATE s.c) | \
         CREATE INDEX ti2 ON public.t USING btree (a COLLATE s.cc, b) | \
         CREATE UNIQUE INDEX ti3 ON public.t USING btree (b COLLATE s.cc DESC)\nC SELECT 1",
    ),
    (
        "SELECT c.collname FROM pg_index i JOIN pg_collation c \
         ON c.oid = ANY (i.indcollation::oid[]) WHERE i.indexrelid = 'ti2'::regclass ORDER BY 1",
        "T collname:19\nD cc\nD default\nC SELECT 2",
    ),
    ("SET enable_seqscan = off", "C SET"),
    (
        "SELECT a FROM t ORDER BY a COLLATE s.c",
        "T a:25\nD _x\nD a\nD A\nD b\nD B\nC SELECT 5",
    ),
    (
        "SELECT a FROM t WHERE a COLLATE s.cc > 'Z' ORDER BY a COLLATE s.cc",
        "T a:25\nD _x\nD a\nD b\nC SELECT 3",
    ),
    ("RESET enable_seqscan", "C RESET"),
    ("INSERT INTO t VALUES ('d', 'x')", "E 23505"),
    ("DROP COLLATION s.cc", "E 2BP01"),
    (
        "ALTER COLLATION s.c RENAME TO c2; ALTER SCHEMA s RENAME TO s2",
        "C ALTER COLLATION\nC ALTER SCHEMA",
    ),
    (
        DEFS,
        "T string_agg:25\nD CREATE INDEX ti1 ON public.t USING btree (a COLLATE s2.c2) | \
         CREATE INDEX ti2 ON public.t USING btree (a COLLATE s2.cc, b) | \
         CREATE UNIQUE INDEX ti3 ON public.t USING btree (b COLLATE s2.cc DESC)\nC SELECT 1",
    ),
    ("SET search_path = ''", "C SET"),
    (
        "CREATE INDEX ui ON public.t (lower(b) COLLATE s2.c2); \
         SELECT pg_get_indexdef('public.ui'::regclass)",
        "C CREATE INDEX\nT pg_get_indexdef:25\n\
         D CREATE INDEX ui ON public.t USING btree (lower(b) COLLATE s2.c2)\nC SELECT 1",
    ),
    ("RESET search_path", "C RESET"),
    ("DROP INDEX ui", "C DROP INDEX"),
    (
        "CREATE TABLE w (a int); CREATE INDEX wi ON w (a COLLATE s2.c2)",
        "C CREATE TABLE\nE 42804",
    ),
];

#[test]
fn an_index_key_takes_a_collation_create_collation_made() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for (sql, want) in CASES {
        assert_eq!(simple(&mut s, sql), want, "{sql}");
    }
    // the key is ordered by the collation, so the index answers its ORDER BY
    let plan = simple(
        &mut s,
        "SET enable_seqscan = off; \
         EXPLAIN (COSTS OFF) SELECT a FROM t ORDER BY a COLLATE s2.c2 LIMIT 3; \
         RESET enable_seqscan",
    );
    assert!(plan.contains(" using ti1 on t"), "{plan}");
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(
            simple(s, DEFS),
            "T string_agg:25\nD CREATE INDEX ti1 ON public.t USING btree (a COLLATE s2.c2) | \
             CREATE INDEX ti2 ON public.t USING btree (a COLLATE s2.cc, b) | \
             CREATE UNIQUE INDEX ti3 ON public.t USING btree (b COLLATE s2.cc DESC)\nC SELECT 1"
        );
        assert_eq!(
            simple(
                s,
                "SELECT string_agg(a, ',' ORDER BY a COLLATE s2.c2) FROM t"
            ),
            "T string_agg:25\nD _x,a,A,b,B\nC SELECT 1"
        );
        assert_eq!(simple(s, "DROP COLLATION s2.cc"), "E 2BP01");
    });
    assert_eq!(
        simple(
            &mut s_after(&dir),
            "DROP COLLATION s2.c2 CASCADE; DROP COLLATION s2.cc CASCADE"
        ),
        "C DROP COLLATION\nC DROP COLLATION"
    );
    assert_eq!(
        simple(
            &mut s_after(&dir),
            "SELECT count(*) FROM pg_indexes WHERE tablename = 't'"
        ),
        "T count:20\nD 0\nC SELECT 1"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

fn s_after(dir: &std::path::Path) -> std::net::TcpStream {
    crate::e2e_drop_column_920::reconnect(dir)
}

const COPIED: [(&str, &str); 6] = [
    (
        "CREATE SCHEMA s; CREATE COLLATION s.c (locale = 'C'); CREATE TABLE t (a text); \
         CREATE INDEX ti ON t (a COLLATE s.c)",
        "C CREATE SCHEMA\nC CREATE COLLATION\nC CREATE TABLE\nC CREATE INDEX",
    ),
    (
        "CREATE TABLE t2 (LIKE t INCLUDING INDEXES)",
        "C CREATE TABLE",
    ),
    (
        "SELECT indexdef FROM pg_indexes WHERE tablename = 't2'",
        "T indexdef:25\nD CREATE INDEX t2_a_idx ON public.t2 USING btree (a COLLATE s.c)\n\
         C SELECT 1",
    ),
    (
        "CREATE TABLE q (a text); CREATE UNIQUE INDEX qu ON q (a COLLATE s.c)",
        "C CREATE TABLE\nC CREATE INDEX",
    ),
    (
        "INSERT INTO q VALUES ('x') ON CONFLICT (a COLLATE s.c) DO NOTHING",
        "C INSERT 0 1",
    ),
    (
        "INSERT INTO q VALUES ('x') ON CONFLICT (a COLLATE s.c) DO NOTHING",
        "C INSERT 0 0",
    ),
];

#[test]
fn a_copied_index_keeps_the_collation_and_on_conflict_names_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in COPIED {
        assert_eq!(simple(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

/// DROP COLLATION names an index by its bare name where the search path
/// reaches it, and a constraint cannot adopt an index whose key orders by
/// a collation other than its column's (42809), so CASCADE never leaves
/// a constraint without its index.
#[test]
fn a_drop_names_a_visible_index_bare_and_no_constraint_adopts_a_collated_key() {
    use crate::e2e_table_locks_920::err_detail;
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    assert_eq!(
        simple(
            &mut s,
            "CREATE SCHEMA s; CREATE COLLATION s.c (locale = 'C'); CREATE SCHEMA o; \
             CREATE TABLE o.t (a text); CREATE INDEX ti ON o.t (a COLLATE s.c); \
             CREATE TABLE pt (a text); CREATE INDEX pti ON pt (a COLLATE s.c)"
        ),
        "C CREATE SCHEMA\nC CREATE COLLATION\nC CREATE SCHEMA\nC CREATE TABLE\n\
         C CREATE INDEX\nC CREATE TABLE\nC CREATE INDEX"
    );
    let refused = "2BP01 cannot drop collation s.c because other objects depend on it";
    let (e, d) = err_detail(&mut s, "DROP COLLATION s.c");
    assert_eq!(e, refused);
    assert_eq!(
        d,
        "index o.ti depends on collation s.c\nindex pti depends on collation s.c"
    );
    assert_eq!(simple(&mut s, "SET search_path = o, public"), "C SET");
    let (e, d) = err_detail(&mut s, "DROP COLLATION s.c");
    assert_eq!(e, refused);
    assert_eq!(
        d,
        "index ti depends on collation s.c\nindex pti depends on collation s.c"
    );
    assert_eq!(simple(&mut s, "RESET search_path"), "C RESET");
    assert_eq!(
        simple(
            &mut s,
            "CREATE TABLE u (a text); CREATE UNIQUE INDEX ui ON u (a COLLATE s.c)"
        ),
        "C CREATE TABLE\nC CREATE INDEX"
    );
    let (e, d) = err_detail(
        &mut s,
        "ALTER TABLE u ADD CONSTRAINT uq UNIQUE USING INDEX ui",
    );
    assert_eq!(
        e,
        "42809 index \"ui\" column number 1 does not have default sorting behavior"
    );
    assert_eq!(
        d,
        "Cannot create a primary key or unique constraint using such an index."
    );
    assert_eq!(
        simple(&mut s, "DROP COLLATION s.c CASCADE"),
        "C DROP COLLATION"
    );
    assert_eq!(
        simple(
            &mut s,
            "SELECT count(*) FROM pg_indexes WHERE indexname IN ('ti', 'pti', 'ui', 'uq')"
        ),
        "T count:20\nD 0\nC SELECT 1"
    );
    assert_eq!(
        simple(
            &mut s,
            "SELECT count(*) FROM pg_constraint WHERE conrelid = 'u'::regclass"
        ),
        "T count:20\nD 0\nC SELECT 1"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// An unqualified `COLLATE "C"` in ON CONFLICT is `pg_catalog`'s unless
/// the search path lists a schema before `pg_catalog` that has one.
const BUILTIN_FIRST: [(&str, &str); 10] = [
    (
        "CREATE COLLATION public.\"C\" (locale = 'C'); CREATE TABLE q (a text); \
         CREATE UNIQUE INDEX qu ON q (a COLLATE public.\"C\")",
        "C CREATE COLLATION\nC CREATE TABLE\nC CREATE INDEX",
    ),
    (
        "INSERT INTO q VALUES ('x') ON CONFLICT (a COLLATE \"C\") DO NOTHING",
        "E 42P10",
    ),
    (
        "INSERT INTO q VALUES ('x') ON CONFLICT (a COLLATE public.\"C\") DO NOTHING",
        "C INSERT 0 1",
    ),
    ("SET search_path = public, pg_catalog", "C SET"),
    (
        "INSERT INTO q VALUES ('x') ON CONFLICT (a COLLATE \"C\") DO NOTHING",
        "C INSERT 0 0",
    ),
    ("RESET search_path", "C RESET"),
    (
        "CREATE TABLE q2 (a text); CREATE UNIQUE INDEX q2u ON q2 (a COLLATE \"C\")",
        "C CREATE TABLE\nC CREATE INDEX",
    ),
    (
        "INSERT INTO q2 VALUES ('x') ON CONFLICT (a COLLATE \"C\") DO NOTHING",
        "C INSERT 0 1",
    ),
    (
        "INSERT INTO q2 VALUES ('x') ON CONFLICT (a COLLATE public.\"C\") DO NOTHING",
        "E 42P10",
    ),
    (
        "INSERT INTO q2 VALUES ('x') ON CONFLICT (a COLLATE pg_catalog.\"C\") DO NOTHING",
        "C INSERT 0 0",
    ),
];

#[test]
fn on_conflict_reads_an_unqualified_collation_along_the_path() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in BUILTIN_FIRST {
        assert_eq!(simple(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A range over a composite index whose key collation is not its column's
/// answers by the collation the query compares with.
const RANGES: [(&str, &str); 12] = [
    (
        "CREATE TABLE r (a text COLLATE \"en-x-icu\", b int); \
         CREATE INDEX ri ON r (a COLLATE \"C\", b)",
        "C CREATE TABLE\nC CREATE INDEX",
    ),
    (
        "INSERT INTO r SELECT x, g FROM unnest(ARRAY['a', 'B', 'b', 'C', 'Z', 'z', 'e', 'E', \
         'é', '_x', '1']) x, generate_series(1, 3) g; ANALYZE r",
        "C INSERT 0 33\nC ANALYZE",
    ),
    (
        "SELECT string_agg(a || b, ',' ORDER BY a, b) FROM r WHERE a > 'B' AND a < 'z'",
        "T string_agg:25\nD C1,C2,C3,e1,e2,e3,E1,E2,E3,é1,é2,é3\nC SELECT 1",
    ),
    (
        "SELECT string_agg(a || b, ',' ORDER BY a COLLATE \"C\", b) FROM r \
         WHERE a COLLATE \"C\" > 'B' AND a COLLATE \"C\" < 'z'",
        "T string_agg:25\nD C1,C2,C3,E1,E2,E3,Z1,Z2,Z3,_x1,_x2,_x3,a1,a2,a3,b1,b2,b3,e1,e2,e3\n\
         C SELECT 1",
    ),
    (
        "SELECT string_agg(a || b, ',' ORDER BY a, b) FROM r \
         WHERE a >= 'b' AND a <= 'e' AND b = 2",
        "T string_agg:25\nD b2,B2,C2,e2\nC SELECT 1",
    ),
    (
        "CREATE SCHEMA s; CREATE COLLATION s.u (provider = icu, locale = 'und'); \
         CREATE TABLE r2 (a text COLLATE \"C\", b int); CREATE INDEX r2i ON r2 (a COLLATE s.u, b); \
         INSERT INTO r2 SELECT a, b FROM r; ANALYZE r2",
        "C CREATE SCHEMA\nC CREATE COLLATION\nC CREATE TABLE\nC CREATE INDEX\nC INSERT 0 33\n\
         C ANALYZE",
    ),
    ("SET enable_seqscan = off", "C SET"),
    (
        "SELECT string_agg(a || b, ',' ORDER BY a, b) FROM r WHERE a > 'B' AND a < 'z'",
        "T string_agg:25\nD C1,C2,C3,e1,e2,e3,E1,E2,E3,é1,é2,é3\nC SELECT 1",
    ),
    (
        "SELECT string_agg(a || b, ',' ORDER BY a COLLATE \"C\", b) FROM r \
         WHERE a COLLATE \"C\" BETWEEN 'C' AND 'b' AND b > 1",
        "T string_agg:25\nD C2,C3,E2,E3,Z2,Z3,_x2,_x3,a2,a3,b2,b3\nC SELECT 1",
    ),
    (
        "SELECT string_agg(a || b, ',' ORDER BY a, b) FROM r2 WHERE a > 'B' AND a < 'z'",
        "T string_agg:25\nD C1,C2,C3,E1,E2,E3,Z1,Z2,Z3,_x1,_x2,_x3,a1,a2,a3,b1,b2,b3,e1,e2,e3\n\
         C SELECT 1",
    ),
    (
        "SELECT string_agg(a || b, ',' ORDER BY a COLLATE s.u, b) FROM r2 \
         WHERE a COLLATE s.u > 'B' AND a COLLATE s.u < 'z' AND b <> 2",
        "T string_agg:25\nD C1,C3,e1,e3,E1,E3,é1,é3\nC SELECT 1",
    ),
    (
        "SELECT a, b FROM r2 WHERE a COLLATE s.u >= 'Z' ORDER BY a COLLATE s.u, b LIMIT 4",
        "T a:25 b:23\nD Z|1\nD Z|2\nD Z|3\nC SELECT 3",
    ),
];

#[test]
fn a_range_over_a_key_collated_otherwise_answers_by_the_query_collation() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in RANGES {
        assert_eq!(simple(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
