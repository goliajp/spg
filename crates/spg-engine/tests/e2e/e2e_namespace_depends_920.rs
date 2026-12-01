//! 9.2.0 — pg_depend records each object's edge to the schema it is in
//! (`n`), as PostgreSQL 18.6 does: a table, view, materialized view and
//! sequence (not an index), an enum, a domain and a composite type, a
//! function; and a user rule's edge to its table (`a`). SPG recorded
//! neither. Expected values are PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn an_object_depends_on_its_schema() {
    let mut e = Engine::new();
    for (sql, want) in [
        ("CREATE SCHEMA ds", ""),
        ("CREATE TABLE ds.t (a int)", ""),
        ("CREATE INDEX ti ON ds.t (a)", ""),
        ("CREATE VIEW ds.v AS SELECT a FROM ds.t", ""),
        ("CREATE MATERIALIZED VIEW ds.mv AS SELECT a FROM ds.t", ""),
        ("CREATE SEQUENCE ds.s", ""),
        ("CREATE TYPE ds.e AS ENUM ('x')", ""),
        ("CREATE DOMAIN ds.d AS int", ""),
        ("CREATE TYPE ds.c AS (x int)", ""),
        (
            "CREATE FUNCTION ds.f() RETURNS int LANGUAGE sql AS 'select 1'",
            "",
        ),
        ("CREATE RULE r AS ON INSERT TO ds.t DO ALSO NOTIFY ch", ""),
        (
            "SELECT classid::regclass, deptype, count(*) FROM pg_depend WHERE refclassid = 'pg_namespace'::regclass AND refobjid = 'ds'::regnamespace GROUP BY 1, 2 ORDER BY 1, 2",
            "pg_type|n|3\npg_proc|n|1\npg_class|n|4",
        ),
        (
            "SELECT deptype FROM pg_depend WHERE classid = 'pg_rewrite'::regclass AND objid = (SELECT oid FROM pg_rewrite WHERE rulename = 'r') AND refobjid = 'ds.t'::regclass",
            "a",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}

/// pg_dump asks pg_depend in a correlated subquery for every function, with
/// `classid = 'pg_extension'::regclass`. The cast walked the catalog again for
/// every row of every run of the subquery: on a debug build 200 runs took
/// about ten seconds, and a whole getFuncs about two minutes. A statement
/// now looks each name up once, so the query costs about what it costs with
/// the oid written out; each is timed twice in the same process, so a busy
/// machine slows both alike.
#[test]
fn a_constant_regclass_cast_is_looked_up_once_a_statement() {
    let mut e = Engine::new();
    let oid = run(&mut e, "SELECT 'pg_extension'::regclass::oid");
    let mut best = |class: &str| {
        let sql = format!(
            "SELECT g FROM generate_series(1, 200) g WHERE NOT EXISTS \
             (SELECT 1 FROM pg_depend WHERE classid = {class} AND objid = g AND deptype = 'e')"
        );
        (0..2)
            .map(|_| {
                let started = std::time::Instant::now();
                let rows = run(&mut e, &sql);
                assert_eq!(rows.lines().count(), 200, "{rows}");
                started.elapsed()
            })
            .min()
            .unwrap()
    };
    let (cast, written) = (best("'pg_extension'::regclass"), best(&oid));
    assert!(cast < written * 3, "{cast:?} against {written:?}");
}

/// A WHERE over a set-returning function in FROM, which an aggregate or a
/// GROUP BY reads, runs a correlated subquery for each row. It was given to
/// the evaluator that cannot run one: `subquery reached row eval — engine
/// resolver bug`, for generate_series, unnest and jsonb_each_text alike. The
/// answers are PostgreSQL 18's.
#[test]
fn a_where_over_a_function_in_from_runs_its_subqueries() {
    let mut e = Engine::new();
    for (sql, want) in [
        (
            "SELECT count(*) FROM generate_series(1, 3) g WHERE EXISTS (SELECT 1 WHERE g > 1)",
            "2",
        ),
        (
            "SELECT count(*) FROM unnest(array[1, 2, 3]) g WHERE EXISTS (SELECT 1 WHERE g > 1)",
            "2",
        ),
        (
            "SELECT sum(g) FROM generate_series(1, 5) g \
             WHERE NOT EXISTS (SELECT 1 FROM generate_series(2, 3) h WHERE h = g)",
            "10",
        ),
        (
            "SELECT g, count(*) FROM generate_series(1, 4) g \
             WHERE g IN (SELECT x FROM generate_series(1, g) x WHERE x % 2 = 0) GROUP BY g ORDER BY g",
            "2|1\n4|1",
        ),
        (
            "SELECT max(g) FROM generate_series(1, 4) g WHERE (SELECT g * 2) > 4",
            "4",
        ),
        (
            "SELECT count(*) FROM jsonb_each_text('{\"a\": \"1\", \"b\": \"2\"}') j \
             WHERE EXISTS (SELECT 1 WHERE j.key > 'a')",
            "1",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}

/// A function called while a SELECT reads a catalog view may read another
/// one: its query made the views it reads, where it only had the ones the
/// SELECT named and answered `relation "__spg_pg_class" does not exist`.
#[test]
fn a_function_reads_catalog_views_the_query_calling_it_does_not() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE pf (a int)",
        "CREATE FUNCTION f2(o oid) RETURNS text LANGUAGE sql AS \
         $$ SELECT relname::text FROM pg_class WHERE oid = o $$",
        "CREATE FUNCTION f5(o oid) RETURNS text LANGUAGE plpgsql AS \
         $$ BEGIN RETURN (SELECT relname FROM pg_class WHERE oid = o)::text; END $$",
        "CREATE FUNCTION f6() RETURNS bigint LANGUAGE sql AS $$ SELECT count(*) FROM pg_locks $$",
    ] {
        e.execute(sql).unwrap();
    }
    for (sql, want) in [
        (
            "SELECT f2(refobjid) FROM pg_depend WHERE refobjid = 'pf'::regclass LIMIT 1",
            "pf",
        ),
        (
            "SELECT f5(refobjid) FROM pg_depend WHERE refobjid = 'pf'::regclass LIMIT 1",
            "pf",
        ),
        (
            "SELECT f2(t.x) FROM pg_namespace n, (VALUES ('pf'::regclass::oid)) t(x) LIMIT 1",
            "pf",
        ),
        ("SELECT f6() >= 0 FROM pg_namespace LIMIT 1", "t"),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}

/// pg_depend's edges to columns, which SPG did not record at all: what each
/// constraint's key and each index reads, a CHECK's predicate and a foreign
/// key's referenced columns, a generated column's expression, and each key's
/// index on its constraint. The rows are PostgreSQL 18's.
#[test]
fn pg_depend_records_what_depends_on_each_column() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE pp (b int PRIMARY KEY, u int UNIQUE)",
        "CREATE TABLE pf (id int PRIMARY KEY, a int NOT NULL, b int REFERENCES pp, c int, d int, \
         UNIQUE (c, d), CHECK (c > 0), CONSTRAINT pfa CHECK (a > 0 AND d > a), \
         e int GENERATED ALWAYS AS (a + 1) STORED, f int DEFAULT 0)",
        "CREATE INDEX pf_expr ON pf ((b + 1)) WHERE d > 0",
        "CREATE INDEX pf_c ON pf (c)",
    ] {
        e.execute(sql).unwrap();
    }
    let on_columns = "SELECT coalesce(c.relname::text, k.conname::text, 'default ' || a.adnum) || ' ' || r.relname || ' ' || d.refobjsubid || ' ' || d.deptype::text FROM pg_depend d JOIN pg_class r ON r.oid = d.refobjid LEFT JOIN pg_class c ON d.classid = 'pg_class'::regclass AND c.oid = d.objid LEFT JOIN pg_constraint k ON d.classid = 'pg_constraint'::regclass AND k.oid = d.objid LEFT JOIN pg_attrdef a ON d.classid = 'pg_attrdef'::regclass AND a.oid = d.objid WHERE r.relname IN ('pf', 'pp', 'pp_pkey') AND d.classid IN ('pg_class'::regclass, 'pg_constraint'::regclass, 'pg_attrdef'::regclass) AND (d.refobjsubid > 0 OR c.relname LIKE '%expr' OR k.conname LIKE '%fkey') ORDER BY 1;";
    assert_eq!(
        run(&mut e, on_columns),
        "default 6 pf 2 n\ndefault 6 pf 6 i\ndefault 7 pf 7 a\npf_a_not_null pf 2 a\npf_b_fkey pf 3 a\npf_b_fkey pp 1 n\npf_b_fkey pp_pkey 0 n\npf_c pf 4 a\npf_c_check pf 4 a\npf_c_check pf 4 n\npf_c_d_key pf 4 a\npf_c_d_key pf 5 a\npf_expr pf 0 a\npf_expr pf 3 a\npf_expr pf 5 a\npf_id_not_null pf 1 a\npf_pkey pf 1 a\npfa pf 2 a\npfa pf 2 n\npfa pf 5 a\npfa pf 5 n\npp_b_not_null pp 1 a\npp_pkey pp 1 a\npp_u_key pp 2 a"
    );
    // the catalogs' own constraints are pinned, with no edge at all
    let pinned = "SELECT count(*) FROM pg_depend WHERE classid = 'pg_constraint'::regclass \
                  AND refobjsubid > 0 AND refobjid < 16384";
    assert_eq!(run(&mut e, pinned), "0");
    let on_constraints = "SELECT c.relname || ' ' || k.conname || ' ' || d.deptype::text FROM pg_depend d JOIN pg_class c ON d.classid = 'pg_class'::regclass AND c.oid = d.objid JOIN pg_constraint k ON d.refclassid = 'pg_constraint'::regclass AND k.oid = d.refobjid WHERE c.relname ~ '^(pf|pp)' ORDER BY 1;";
    assert_eq!(
        run(&mut e, on_constraints),
        "pf_c_d_key pf_c_d_key i\npf_pkey pf_pkey i\npp_pkey pp_pkey i\npp_u_key pp_u_key i"
    );
}
