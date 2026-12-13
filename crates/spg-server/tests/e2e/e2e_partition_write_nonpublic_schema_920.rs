//! 9.2.0 — a partitioned or inherited table is known by its key, not by the
//! name a statement wrote.
//!
//! The children of a parent were looked up under the written name, while
//! each child records its parent's key. For a parent in another schema than
//! `public`, reached along the search path without the schema, an INSERT
//! found no partition, an UPDATE or DELETE changed nothing and CREATE INDEX
//! built nothing. The other way round, `public`'s key is a bare name, so with
//! a namesake earlier on the path the namesake was taken for the parent or
//! for the child. Expected values are PostgreSQL 18.6's for the same
//! statements, in the home database and in a created one.

use crate::e2e_database_names_920::login;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, q, unique_dir};

/// Run `steps` in the home database and in a created one, each a statement
/// and its rows or its error; then `kept` before and after the server is
/// killed.
fn run(steps: &[(&str, &str)], kept: &[(&str, &str)]) {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE DATABASE made");
    for db in [None, Some("made")] {
        let addr = std::fs::read_to_string(dir.join("addr")).unwrap();
        let mut s = login(&addr, db).unwrap();
        for (sql, expected) in steps.iter().chain(kept) {
            let got = match q(&mut s, sql) {
                Ok(rows) => rows.join(","),
                Err(e) => e,
            };
            assert_eq!(&got, expected, "{db:?}: {sql}");
        }
    }
    child.kill().unwrap();
    child.wait().unwrap();
    (child, _) = start(&dir);
    for db in [None, Some("made")] {
        let addr = std::fs::read_to_string(dir.join("addr")).unwrap();
        let mut s = login(&addr, db).unwrap();
        ok(&mut s, "SET search_path = s, public");
        for (sql, expected) in kept {
            assert_eq!(
                &ok(&mut s, sql).join(","),
                expected,
                "{db:?} reopened: {sql}"
            );
        }
    }
    child.kill().unwrap();
    child.wait().unwrap();
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_parent_reached_along_the_path_routes_and_expands() {
    run(
        &[
            ("CREATE SCHEMA s", ""),
            ("SET search_path = s, public", ""),
            ("CREATE TABLE r (k int, v text) PARTITION BY RANGE (k)", ""),
            (
                "CREATE TABLE r1 PARTITION OF r FOR VALUES FROM (0) TO (10)",
                "",
            ),
            (
                "CREATE TABLE r2 PARTITION OF r FOR VALUES FROM (10) TO (20)",
                "",
            ),
            ("CREATE TABLE l (k text, v int) PARTITION BY LIST (k)", ""),
            ("CREATE TABLE la PARTITION OF l FOR VALUES IN ('a')", ""),
            ("CREATE TABLE lb PARTITION OF l FOR VALUES IN ('b')", ""),
            (
                "INSERT INTO r VALUES (1, 'a'), (11, 'b') RETURNING tableoid::regclass, *",
                "r1|1|a,r2|11|b",
            ),
            ("INSERT INTO r SELECT k + 1, v || 's' FROM r", ""),
            ("INSERT INTO l VALUES ('a', 1), ('b', 2)", ""),
            ("INSERT INTO l SELECT k, v + 2 FROM l", ""),
            (
                "INSERT INTO r VALUES (99, 'x')",
                "23514 no partition of relation \"r\" found for row",
            ),
            ("UPDATE r SET v = 'u' WHERE k = 1 RETURNING r.k", "1"),
            ("UPDATE r SET k = k + 10 WHERE k = 2 RETURNING k", "12"),
            ("UPDATE l SET k = 'b' WHERE v = 1 RETURNING *", "b|1"),
            ("DELETE FROM r WHERE k = 11 RETURNING v", "b"),
            ("DELETE FROM l WHERE v = 2 RETURNING k", "b"),
            ("CREATE INDEX rv ON r (v)", ""),
            ("CREATE UNIQUE INDEX lu ON l (k, v)", ""),
            (
                "SELECT tablename, count(*) FROM pg_indexes WHERE schemaname = 's' \
                 GROUP BY 1 ORDER BY 1",
                "l|1,la|1,lb|1,r|1,r1|1,r2|1",
            ),
            (
                "INSERT INTO l VALUES ('b', 1) ON CONFLICT (k, v) DO UPDATE SET v = l.v + 50 \
                 RETURNING v",
                "51",
            ),
            (
                "CREATE FUNCTION f(int) RETURNS bigint LANGUAGE plpgsql AS $$ BEGIN \
                 INSERT INTO r VALUES ($1, 'f'); UPDATE r SET v = 'g' WHERE k = $1; \
                 INSERT INTO l SELECT 'a', $1; DELETE FROM l WHERE v = 3; \
                 RETURN (SELECT count(*) FROM r) + (SELECT count(*) FROM l); END $$",
                "",
            ),
            ("SELECT f(5)", "7"),
            (
                "CREATE FUNCTION g(int) RETURNS int LANGUAGE sql AS \
                 $$ INSERT INTO r VALUES ($1, 'sql') RETURNING k $$",
                "",
            ),
            ("SELECT g(6)", "6"),
            (
                "MERGE INTO r USING (VALUES (6, 'm'), (16, 'n')) x(a, b) ON r.k = x.a \
                 WHEN MATCHED THEN UPDATE SET k = 17, v = x.b \
                 WHEN NOT MATCHED THEN INSERT VALUES (x.a, x.b) RETURNING r.k",
                "17,16",
            ),
            ("PREPARE p AS INSERT INTO r VALUES ($1, 'p')", ""),
            ("EXECUTE p (7)", ""),
            (
                "WITH i AS (INSERT INTO r VALUES (8, 'w') RETURNING k) SELECT * FROM i",
                "8",
            ),
            (
                "EXPLAIN (COSTS OFF) SELECT * FROM r WHERE k = 5",
                "Seq Scan on r1 r,  Filter: (k = 5)",
            ),
        ],
        &[
            (
                "SELECT tableoid::regclass, * FROM r ORDER BY 2, 3",
                "r1|1|u,r1|5|g,r1|7|p,r1|8|w,r2|12|as,r2|12|bs,r2|16|n,r2|17|m",
            ),
            (
                "SELECT tableoid::regclass, * FROM l ORDER BY 2, 3",
                "la|a|5,lb|b|4,lb|b|51",
            ),
            ("SELECT * FROM s.l ORDER BY 2 LIMIT 1", "b|4"),
        ],
    );
}

#[test]
fn an_inheritance_parent_reached_along_the_path_expands() {
    run(
        &[
            ("CREATE SCHEMA s", ""),
            ("CREATE TABLE p (a int)", ""),
            ("CREATE TABLE c () INHERITS (p)", ""),
            ("INSERT INTO c VALUES (100)", ""),
            ("SET search_path = s, public", ""),
            ("CREATE TABLE p (a int)", ""),
            ("CREATE TABLE c () INHERITS (p)", ""),
            ("CREATE TABLE d (a int)", ""),
            ("ALTER TABLE d INHERIT s.p", ""),
            ("INSERT INTO p VALUES (1)", ""),
            ("INSERT INTO c VALUES (2), (3)", ""),
            ("INSERT INTO d VALUES (4)", ""),
            ("SELECT count(*), max(a) FROM p", "4|4"),
            (
                "UPDATE p SET a = a + 10 WHERE a > 1 RETURNING a",
                "12,13,14",
            ),
            ("DELETE FROM p WHERE a = 13 RETURNING a", "13"),
            ("UPDATE ONLY p SET a = 5 RETURNING a", "5"),
            ("ALTER TABLE d NO INHERIT p", ""),
            ("SELECT count(*) FROM p", "2"),
            ("WITH p AS (SELECT 99 a) SELECT * FROM p", "99"),
            ("CREATE TABLE o (a int)", ""),
            ("CREATE TABLE oc () INHERITS (o)", ""),
            ("INSERT INTO oc VALUES (7), (8)", ""),
            ("SELECT count(*) FROM o", "2"),
            ("SELECT max(a) FROM o", "8"),
            ("SELECT a FROM o ORDER BY a DESC LIMIT 1", "8"),
            (
                "SELECT count(*) FROM (VALUES (7), (9)) v(x) WHERE EXISTS \
                 (SELECT 1 FROM o WHERE o.a = v.x)",
                "1",
            ),
        ],
        &[
            ("SELECT * FROM p ORDER BY 1", "5,12"),
            ("SELECT * FROM public.p ORDER BY 1", "100"),
        ],
    );
}

#[test]
fn a_namesake_earlier_on_the_path_is_neither_parent_nor_child() {
    run(
        &[
            ("CREATE SCHEMA s", ""),
            ("CREATE TABLE t (k int, v text) PARTITION BY RANGE (k)", ""),
            (
                "CREATE TABLE t1 PARTITION OF t FOR VALUES FROM (0) TO (10)",
                "",
            ),
            ("SET search_path = s, public", ""),
            ("CREATE TABLE t (z int)", ""),
            ("CREATE TABLE t1 (z int)", ""),
            ("CREATE TABLE t2 (z int)", ""),
            ("INSERT INTO t VALUES (1)", ""),
            ("INSERT INTO t1 VALUES (1)", ""),
            (
                "CREATE TABLE public.t2 PARTITION OF public.t FOR VALUES FROM (10) TO (20)",
                "",
            ),
            ("CREATE TABLE public.t3 (k int, v text)", ""),
            (
                "ALTER TABLE public.t ATTACH PARTITION public.t3 FOR VALUES FROM (20) TO (30)",
                "",
            ),
            (
                "INSERT INTO public.t VALUES (1, 'a'), (2, 'b'), (11, 'c'), (21, 'd')",
                "",
            ),
            (
                "INSERT INTO public.t1 VALUES (15, 'x')",
                "23514 new row for relation \"t1\" violates partition constraint",
            ),
            (
                "UPDATE public.t SET v = t.v || 'u' WHERE t.k = 1 RETURNING t.*",
                "1|au",
            ),
            (
                "UPDATE public.t SET k = 12 WHERE public.t.k = 2 RETURNING t.v",
                "b",
            ),
            ("DELETE FROM public.t WHERE t.k = 11 RETURNING t.v", "c"),
            (
                "MERGE INTO public.t USING (VALUES (12)) x(a) ON t.k = x.a \
                 WHEN MATCHED THEN UPDATE SET k = 3 RETURNING t.*",
                "3|b",
            ),
            ("CREATE UNIQUE INDEX tk ON public.t (k)", ""),
            (
                "SELECT schemaname, tablename FROM pg_indexes WHERE tablename LIKE 't%' \
                 AND schemaname IN ('s', 'public') ORDER BY 1, 2",
                "public|t,public|t1,public|t2,public|t3",
            ),
            (
                "INSERT INTO public.t VALUES (3, 'dup')",
                "23505 duplicate key value violates unique constraint \"t1_k_idx\"",
            ),
            (
                "INSERT INTO public.t VALUES (3, 'e') ON CONFLICT (k) \
                 DO UPDATE SET v = t.v || excluded.v RETURNING t.v",
                "be",
            ),
            (
                "TRUNCATE ONLY public.t",
                "42809 cannot truncate only a partitioned table",
            ),
            ("ALTER TABLE public.t ADD COLUMN n int DEFAULT 7", ""),
            ("ALTER TABLE public.t DETACH PARTITION public.t3", ""),
            (
                "SELECT pg_get_expr(relpartbound, oid) FROM pg_class \
                 WHERE oid = 'public.t2'::regclass",
                "FOR VALUES FROM (10) TO (20)",
            ),
            ("SELECT pg_partition_root('public.t1')", "public.t"),
            ("INSERT INTO t VALUES (2)", ""),
            ("UPDATE t SET z = z + 1 RETURNING z", "2,3"),
            ("DELETE FROM t1 RETURNING z", "1"),
        ],
        &[
            ("SELECT * FROM public.t ORDER BY 1", "1|au|7,3|be|7"),
            ("SELECT * FROM public.t3", "21|d|7"),
            ("SELECT * FROM t ORDER BY 1", "2,3"),
            ("SELECT count(*) FROM t1", "0"),
        ],
    );
}

#[test]
fn a_merge_query_a_whole_row_and_a_rule_keep_the_name_written() {
    run(
        &[
            ("CREATE SCHEMA s", ""),
            ("SET search_path = s, public", ""),
            (
                "CREATE TABLE public.t (k int, v text) PARTITION BY RANGE (k)",
                "",
            ),
            (
                "CREATE TABLE public.t1 PARTITION OF public.t FOR VALUES FROM (0) TO (10)",
                "",
            ),
            ("CREATE TABLE t (z int)", ""),
            ("INSERT INTO public.t VALUES (1, 'x')", ""),
            ("CREATE TABLE m (id int, n text)", ""),
            ("INSERT INTO m VALUES (2, 'p')", ""),
            (
                "WITH x AS (UPDATE public.t SET k = k + 1 WHERE t.v = 'x' RETURNING t.k, t.v) \
                 MERGE INTO m USING x ON m.id = x.k WHEN MATCHED THEN UPDATE SET n = x.v \
                 RETURNING m.*",
                "2|x",
            ),
            ("CREATE TABLE r (k int, v text) PARTITION BY RANGE (k)", ""),
            (
                "CREATE TABLE r1 PARTITION OF r FOR VALUES FROM (0) TO (10)",
                "",
            ),
            ("INSERT INTO r VALUES (1, 'a')", ""),
            (
                "SELECT count(*), to_json(r) FROM s.r GROUP BY v",
                "42803 column \"r.*\" must appear in the GROUP BY clause or be used in an \
                 aggregate function",
            ),
            ("CREATE TABLE public.ru (a int)", ""),
            ("CREATE TABLE ru (b int)", ""),
            (
                "CREATE RULE q AS ON DELETE TO public.ru DO INSTEAD NOTHING",
                "",
            ),
            (
                "DELETE FROM public.ru RETURNING a",
                "0A000 cannot perform DELETE RETURNING on relation \"ru\"",
            ),
        ],
        &[("SELECT * FROM public.t", "2|x")],
    );
}

#[test]
fn a_default_partition_blocks_a_concurrent_detach() {
    use crate::common::ChildGuard;
    use crate::e2e_error_position_900::refused;

    let (child, mut s) = start(&unique_dir());
    let _child = ChildGuard(child);
    for sql in [
        "CREATE SCHEMA placement",
        "CREATE TABLE placement.p(i int) PARTITION BY RANGE (i)",
        "CREATE TABLE placement.normal PARTITION OF placement.p FOR VALUES FROM (1) TO (4)",
        "CREATE TABLE placement.other PARTITION OF placement.p DEFAULT",
        "INSERT INTO placement.p VALUES (2), (6)",
    ] {
        ok(&mut s, sql);
    }
    let message = "cannot detach partitions concurrently when a default partition exists";
    for child in ["normal", "other", "missing"] {
        let sql =
            format!("ALTER TABLE placement.p DETACH PARTITION placement.{child} CONCURRENTLY");
        assert_eq!(
            refused(&mut s, &sql),
            ("55000".into(), message.into(), None)
        );
    }
    assert_eq!(
        ok(&mut s, "SELECT i FROM placement.p ORDER BY i"),
        ["2", "6"]
    );
    ok(
        &mut s,
        "ALTER TABLE placement.p DETACH PARTITION placement.other",
    );
    ok(
        &mut s,
        "ALTER TABLE placement.p DETACH PARTITION placement.normal CONCURRENTLY",
    );
    assert_eq!(ok(&mut s, "SELECT count(*) FROM placement.p"), ["0"]);
    assert_eq!(ok(&mut s, "SELECT i FROM placement.normal"), ["2"]);
    assert_eq!(ok(&mut s, "SELECT i FROM placement.other"), ["6"]);
}
