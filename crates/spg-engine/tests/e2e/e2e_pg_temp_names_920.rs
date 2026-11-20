//! 9.2.0 — `pg_temp` names the session's temporary namespace, as on
//! PostgreSQL 18.6: `CREATE TABLE pg_temp.t` makes a temporary table, and
//! `pg_temp.t` reads, writes, alters and drops it (SPG answered `schema
//! "pg_temp" does not exist`). A view over a temporary relation is
//! temporary itself, with PostgreSQL's notice (SPG kept it past the
//! relation it read). A table joined in after the first names the
//! relation as written: `FROM t, public.t` read the temporary `t` twice.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

fn all(e: &mut Engine, steps: &[(&str, &str)]) {
    for (sql, want) in steps {
        assert_eq!(run(e, sql), *want, "{sql}");
    }
}

fn notices(e: &mut Engine) -> Vec<String> {
    e.take_notices().into_iter().map(|n| n.message).collect()
}

#[test]
fn pg_temp_names_the_sessions_temporary_namespace() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            (
                "SELECT 'pg_temp.nosuch'::regclass",
                "ERROR:  42P01: relation \"pg_temp.nosuch\" does not exist",
            ),
            ("CREATE TABLE pg_temp.a (id int PRIMARY KEY, v text)", ""),
            ("INSERT INTO pg_temp.a VALUES (1, 'x')", ""),
            ("SELECT * FROM pg_temp.a", "1|x"),
            (
                "SELECT relpersistence FROM pg_class WHERE oid = 'pg_temp.a'::regclass",
                "t",
            ),
            ("UPDATE pg_temp.a SET v = 'y'", ""),
            ("CREATE TABLE a (id int)", ""),
            // the unqualified name reaches the temporary table first
            ("INSERT INTO a VALUES (9)", ""),
            ("SELECT count(*) FROM a, public.a", "0"),
            ("SELECT count(*) FROM pg_temp.a", "2"),
            ("CREATE SEQUENCE pg_temp.s", ""),
            ("SELECT nextval('pg_temp.s')", "1"),
            ("CREATE INDEX ON pg_temp.a (v)", ""),
            ("ALTER TABLE pg_temp.a ADD COLUMN w int", ""),
            ("ALTER TABLE pg_temp.a RENAME TO b", ""),
            ("SELECT count(*) FROM pg_temp.b", "2"),
            ("SELECT pg_get_serial_sequence('pg_temp.b', 'id')", ""),
            ("DROP SEQUENCE pg_temp.s", ""),
            ("CREATE TEMP TABLE c (id int)", ""),
            ("SELECT pg_temp.c.id FROM pg_temp.c", ""),
        ],
    );
    let _ = notices(&mut e);
    assert_eq!(
        run(&mut e, "CREATE VIEW pg_temp.v AS SELECT * FROM pg_temp.b"),
        ""
    );
    assert_eq!(notices(&mut e), vec!["view \"v\" will be a temporary view"]);
    all(
        &mut e,
        &[
            ("SELECT id, v FROM pg_temp.v ORDER BY 1", "1|y\n9|"),
            (
                "DROP TABLE pg_temp.b",
                "ERROR:  2BP01: cannot drop table b because other objects depend on it\n\
                 DETAIL:  view v depends on table b\n\
                 HINT:  Use DROP ... CASCADE to drop the dependent objects too.",
            ),
            ("DROP VIEW pg_temp.v", ""),
            ("DROP TABLE pg_temp.b", ""),
        ],
    );
}

#[test]
fn a_view_over_a_temporary_relation_is_temporary() {
    let mut e = Engine::new();
    assert_eq!(run(&mut e, "CREATE TEMP TABLE ta (id int)"), "");
    for (view, sql) in [
        ("v1", "CREATE VIEW v1 AS SELECT * FROM ta"),
        ("v2", "CREATE VIEW v2 AS SELECT 1 FROM (SELECT * FROM ta) s"),
    ] {
        let _ = notices(&mut e);
        assert_eq!(run(&mut e, sql), "");
        assert_eq!(
            notices(&mut e),
            vec![format!("view \"{view}\" will be a temporary view")]
        );
        assert_eq!(
            run(
                &mut e,
                &format!("SELECT relpersistence FROM pg_class WHERE relname = '{view}'")
            ),
            "t"
        );
    }
    // a view over permanent tables stays permanent, without a notice
    assert_eq!(run(&mut e, "CREATE TABLE pt (id int)"), "");
    let _ = notices(&mut e);
    assert_eq!(run(&mut e, "CREATE VIEW v3 AS SELECT * FROM pt"), "");
    assert_eq!(notices(&mut e), Vec::<String>::new());
    assert_eq!(
        run(
            &mut e,
            "SELECT relpersistence FROM pg_class WHERE relname = 'v3'"
        ),
        "p"
    );
}

#[test]
fn a_joined_table_names_the_relation_as_written() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE TABLE a (id int)", ""),
            ("INSERT INTO a VALUES (9)", ""),
            ("CREATE TEMP TABLE a (id int)", ""),
            ("INSERT INTO a VALUES (1), (2)", ""),
            ("SELECT count(*) FROM a, public.a", "2"),
            ("SELECT count(*) FROM public.a x JOIN a y ON true", "2"),
            ("SELECT count(*) FROM public.a, public.a b", "1"),
            (
                "SELECT x.id, y.id FROM a x, public.a y ORDER BY 1, 2",
                "1|9\n2|9",
            ),
            ("SELECT x.id, y.id FROM public.a x, public.a y", "9|9"),
            (
                "WITH c AS (SELECT * FROM public.a) SELECT count(*) FROM c, a",
                "2",
            ),
        ],
    );
}

#[test]
fn only_a_relation_goes_in_pg_temp_and_pg_schemas_are_reserved() {
    let mut e = Engine::new();
    let reserved = |n: &str| {
        format!(
            "ERROR:  42939: unacceptable schema name \"{n}\"\n\
             DETAIL:  The prefix \"pg_\" is reserved for system schemas."
        )
    };
    all(
        &mut e,
        &[
            (
                "CREATE TYPE pg_temp.ty AS (a int)",
                "ERROR:  0A000: temporary types are not supported",
            ),
            (
                "CREATE DOMAIN pg_temp.dm AS int",
                "ERROR:  0A000: temporary domains are not supported",
            ),
            (
                "CREATE FUNCTION pg_temp.f() RETURNS int LANGUAGE sql AS 'select 7'",
                "ERROR:  0A000: temporary functions are not supported",
            ),
            (
                "SELECT count(*) FROM pg_namespace WHERE nspname = 'pg_temp'",
                "0",
            ),
            ("CREATE SCHEMA pg_x", &reserved("pg_x")),
            ("CREATE SCHEMA IF NOT EXISTS pg_z", &reserved("pg_z")),
            ("CREATE SCHEMA pg_temp", &reserved("pg_temp")),
        ],
    );
}

#[test]
fn a_joined_table_with_other_columns_reads_public_t() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE TABLE a (id int PRIMARY KEY, pv text)", ""),
            ("INSERT INTO a VALUES (9, 'p9'), (8, 'p8')", ""),
            ("CREATE TEMP TABLE a (tv text, id int)", ""),
            ("INSERT INTO a VALUES ('t1', 1), ('t9', 9)", ""),
            (
                "SELECT a.id, b.pv FROM a JOIN public.a b ON a.id = b.id",
                "9|p9",
            ),
            (
                "SELECT b.id, b.pv FROM a JOIN public.a b ON b.id = a.id ORDER BY 1",
                "9|p9",
            ),
            (
                "SELECT x.id, b.pv FROM a x LEFT JOIN public.a b ON b.id = x.id ORDER BY 1",
                "1|\n9|p9",
            ),
            ("SELECT b.pv FROM public.a b JOIN a x USING (id)", "p9"),
            (
                "SELECT pv, tv FROM a, public.a b ORDER BY 1, 2",
                "p8|t1\np8|t9\np9|t1\np9|t9",
            ),
            (
                "SELECT b FROM a, public.a b ORDER BY 1",
                "(8,p8)\n(8,p8)\n(9,p9)\n(9,p9)",
            ),
        ],
    );
}

#[test]
fn a_subquery_over_public_t_reads_public_t() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE TABLE a (id int PRIMARY KEY, pv text)", ""),
            ("INSERT INTO a VALUES (9, 'p9'), (8, 'p8')", ""),
            ("CREATE TEMP TABLE a (tv text, id int)", ""),
            ("INSERT INTO a VALUES ('t1', 1), ('t9', 9)", ""),
            (
                "SELECT count(*) FROM a WHERE NOT EXISTS (SELECT 1 FROM public.a b WHERE b.id = a.id)",
                "1",
            ),
            (
                "SELECT count(*) FROM a x WHERE EXISTS (SELECT 1 FROM public.a b WHERE b.id = x.id)",
                "1",
            ),
            (
                "SELECT x.id FROM a x WHERE x.id IN (SELECT b.id FROM public.a b) ORDER BY 1",
                "9",
            ),
            (
                "SELECT x.id FROM a x WHERE x.id NOT IN (SELECT b.id FROM public.a b) ORDER BY 1",
                "1",
            ),
            (
                "SELECT x.id, (SELECT count(*) FROM public.a b WHERE b.id = x.id) FROM a x ORDER BY 1",
                "1|0\n9|1",
            ),
            (
                "SELECT x.id, (SELECT b.pv FROM public.a b WHERE b.id = x.id) FROM a x ORDER BY 1",
                "1|\n9|p9",
            ),
            (
                "SELECT x.id, (SELECT b.pv FROM public.a b WHERE b.id = x.id LIMIT 1) FROM a x ORDER BY 1",
                "1|\n9|p9",
            ),
            (
                "SELECT b.id FROM public.a b WHERE EXISTS (SELECT 1 FROM a x WHERE x.id = b.id)",
                "9",
            ),
            (
                "SELECT b.id FROM public.a b WHERE NOT EXISTS (SELECT 1 FROM pg_temp.a x WHERE x.id = b.id)",
                "8",
            ),
            // a key on the temporary table and none on public's: the count still reads public's rows
            ("CREATE TABLE c (id int, pv text)", ""),
            ("INSERT INTO c VALUES (9, 'p9'), (9, 'p9b'), (8, NULL)", ""),
            (
                "CREATE TEMP TABLE c (id int PRIMARY KEY, tv text NOT NULL)",
                "",
            ),
            ("INSERT INTO c VALUES (1, 't1'), (9, 't9')", ""),
            ("CREATE TABLE o (id int)", ""),
            ("INSERT INTO o VALUES (9), (8), (7)", ""),
            (
                "SELECT o.id, (SELECT count(*) FROM public.c b WHERE b.id = o.id) FROM o ORDER BY 1",
                "7|0\n8|1\n9|2",
            ),
            (
                "SELECT o.id, (SELECT count(*) FROM c b WHERE b.id = o.id) FROM o ORDER BY 1",
                "7|0\n8|0\n9|1",
            ),
        ],
    );
}
