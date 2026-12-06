//! 9.2.0 — a view over a temporary table that qualifies a column with the
//! table's name (`SELECT c1.id FROM c1`) was refused when read, `missing
//! FROM-clause entry for table "c1"`: the stored body names the table by
//! its session name, and the qualifier no longer reached it. A view over a
//! temporary table is temporary itself, as in PostgreSQL 18.6.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_view_over_a_temporary_table_reads_its_qualified_columns() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TEMP TABLE c1 (id int, c text)",
        "CREATE TEMP TABLE a1 (id int, a text)",
        "INSERT INTO c1 VALUES (1, 'c1'), (2, 'c2')",
        "INSERT INTO a1 VALUES (1, 'a1')",
        "CREATE TEMP VIEW v1 AS SELECT c1.id FROM c1",
        "CREATE TEMP VIEW v2 AS SELECT c1.id, a1.a FROM c1 LEFT JOIN a1 ON c1.id = a1.id",
        "CREATE VIEW v3 AS SELECT c1.id, a1.a FROM c1 LEFT JOIN (a1 JOIN a1 b ON a1.id = b.id) \
         ON c1.id = a1.id",
    ] {
        e.execute(sql).unwrap();
    }
    for (sql, want) in [
        ("SELECT * FROM v1 ORDER BY 1", "1\n2"),
        ("SELECT * FROM v2 ORDER BY 1", "1|a1\n2|"),
        ("SELECT * FROM v3 ORDER BY 1", "1|a1\n2|"),
        (
            "SELECT pg_get_viewdef('v2'::regclass)",
            " SELECT c1.id,\n    a1.a\n   FROM (c1\n     LEFT JOIN a1 ON ((c1.id = a1.id)));",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}

#[test]
fn a_temp_view_shadows_a_permanent_table_when_read_unqualified() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE namesake (old_name int)",
        "INSERT INTO namesake VALUES (100)",
        "CREATE TEMP VIEW namesake AS SELECT 200 AS new_name",
        "CREATE TABLE destination (x int)",
    ] {
        e.execute(sql).unwrap();
    }
    for (sql, want) in [
        ("SELECT * FROM namesake", "200"),
        ("SELECT * FROM public.namesake", "100"),
        (
            "SELECT a.new_name, b.old_name FROM namesake a CROSS JOIN public.namesake b",
            "200|100",
        ),
        (
            "INSERT INTO destination SELECT new_name FROM namesake RETURNING x",
            "200",
        ),
        (
            "UPDATE destination SET x = new_name + 1 FROM namesake RETURNING x",
            "201",
        ),
        (
            "WITH namesake AS (SELECT 300 AS x) SELECT x FROM namesake",
            "300",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
