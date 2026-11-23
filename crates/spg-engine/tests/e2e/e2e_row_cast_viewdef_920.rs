//! 9.2.0 — `ROW(…)` cast to a composite or a table's row type in a view
//! definition. SPG wrote it as typed, `(ROW(1, 'p'))::gd`; PostgreSQL 18.6
//! writes each field as its analysis leaves it, taken to its field's type
//! (`'p'::text`, `(2)::numeric`, a `'1'` for an integer bare), and the row
//! without parentheses. Expected texts are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_row_cast_reads_back_as_postgresql_writes_it() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE gd (x int, y text)",
        "CREATE TYPE gdc AS (a int, b numeric)",
        "CREATE VIEW rv1 AS SELECT row(1,'p')::gd d",
        "CREATE VIEW rv2 AS SELECT row(1, 2)::gdc c, row(1, 2.5)::gdc c2, row('1', '2')::gdc c3",
        "CREATE VIEW rv3 AS SELECT (1, 'p')::gd d, row(1,'p')::gd = row(1,'p')::gd e",
        "CREATE VIEW rv4 AS SELECT row(x, y)::gd d FROM gd",
        "CREATE VIEW rv5 AS SELECT row(1, null)::gd d, row(1.5, 'p')::gd e",
    ] {
        e.execute(sql).unwrap();
    }
    for (sql, want) in [
        (
            "SELECT pg_get_viewdef('rv1')",
            " SELECT ROW(1, 'p'::text)::gd AS d;",
        ),
        (
            "SELECT pg_get_viewdef('rv2')",
            " SELECT ROW(1, (2)::numeric)::gdc AS c,\n    ROW(1, 2.5)::gdc AS c2,\n    ROW(1, '2'::numeric)::gdc AS c3;",
        ),
        (
            "SELECT pg_get_viewdef('rv3')",
            " SELECT ROW(1, 'p'::text)::gd AS d,\n    (ROW(1, 'p'::text)::gd = ROW(1, 'p'::text)::gd) AS e;",
        ),
        (
            "SELECT pg_get_viewdef('rv4')",
            " SELECT ROW(x, y)::gd AS d\n   FROM gd;",
        ),
        (
            "SELECT pg_get_viewdef('rv5')",
            " SELECT ROW(1, NULL::text)::gd AS d,\n    ROW((1.5)::integer, 'p'::text)::gd AS e;",
        ),
        (
            "SELECT pg_get_viewdef('rv5', true)",
            " SELECT ROW(1, NULL::text)::gd AS d,\n    ROW(1.5::integer, 'p'::text)::gd AS e;",
        ),
        ("SELECT * FROM rv5", "(1,)|(2,p)"),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
    // the text reads back to the same definition
    let def = run(&mut e, "SELECT pg_get_viewdef('rv2')");
    e.execute(&format!("CREATE VIEW rv6 AS {def}")).unwrap();
    assert_eq!(run(&mut e, "SELECT pg_get_viewdef('rv6')"), def);
}

/// The same in a CHECK and a column default, and where no search path is
/// set, as pg_dump reads them: the type with its schema, so the dump
/// restores.
#[test]
fn a_row_cast_in_a_constraint_or_default_and_under_an_empty_path() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE gd (x int, y text)",
        "CREATE TYPE gdc AS (a int, b numeric)",
        "CREATE TABLE ck (r gd CHECK (r <> row(0, 'z')::gd) DEFAULT row(5, 'q')::gd, \
         c gdc DEFAULT row(1, 2)::gdc)",
        "CREATE VIEW vk AS SELECT row(1, 'p')::gd d",
    ] {
        e.execute(sql).unwrap();
    }
    let def = "SELECT pg_get_constraintdef(oid) FROM pg_constraint WHERE conrelid = 'ck'::regclass";
    let defaults = "SELECT string_agg(pg_get_expr(adbin, adrelid), ' | ' ORDER BY adnum) \
                    FROM pg_attrdef WHERE adrelid = 'ck'::regclass";
    for (sql, want) in [
        (def, "CHECK ((r <> ROW(0, 'z'::text)::gd))"),
        (
            defaults,
            "ROW(5, 'q'::text)::gd | ROW(1, (2)::numeric)::gdc",
        ),
        ("CREATE TEMP TABLE gd (z text)", ""),
        (
            "SELECT pg_get_viewdef('vk')",
            " SELECT ROW(1, 'p'::text)::public.gd AS d;",
        ),
        ("DROP TABLE pg_temp.gd", ""),
        ("SET search_path = ''", ""),
        (
            "SELECT pg_get_constraintdef(oid) FROM pg_constraint \
             WHERE conrelid = 'public.ck'::regclass",
            "CHECK ((r <> ROW(0, 'z'::text)::public.gd))",
        ),
        (
            "SELECT pg_get_viewdef('public.vk')",
            " SELECT ROW(1, 'p'::text)::public.gd AS d;",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
