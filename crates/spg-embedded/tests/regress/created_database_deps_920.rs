//! 9.2.0 — in a database made by CREATE DATABASE, a DROP finds what
//! depends on the object as it does in the datadir's own: a domain or a
//! view on a type, a column default on a sequence (a serial's included),
//! a view on a table or a view, a foreign key from another schema; under
//! an empty search path too, as a pg_dump restore runs. Names written in
//! a body, a default or a key lacked the database a created one's keys
//! carry, so each DROP went through and left the dependents broken; a
//! domain left on a dropped type made pg_type unreadable. A renamed type
//! kept its database. Messages are PostgreSQL 18.6's.

use spg_embedded::Database;
use spg_storage::Value;

/// Each statement, and for one PostgreSQL refuses, the lines of its error.
const STEPS: &[(&str, &[&str])] = &[
    ("CREATE TYPE st AS ENUM ('x')", &[]),
    ("CREATE DOMAIN dst AS st", &[]),
    ("CREATE TABLE td (d dst, e st)", &[]),
    ("CREATE VIEW vt AS SELECT 'x'::st AS e", &[]),
    (
        "DROP TYPE st",
        &[
            "cannot drop type st because other objects depend on it",
            "type dst depends on type st",
            "column d of table td depends on type dst",
            "column e of table td depends on type st",
            "view vt depends on type st",
        ],
    ),
    ("CREATE SEQUENCE sq", &[]),
    (
        "CREATE TABLE ts (id int DEFAULT nextval('sq'), k serial)",
        &[],
    ),
    (
        "DROP SEQUENCE sq",
        &[
            "cannot drop sequence sq because other objects depend on it",
            "default value for column id of table ts depends on sequence sq",
        ],
    ),
    (
        "DROP SEQUENCE ts_k_seq",
        &[
            "cannot drop sequence ts_k_seq because other objects depend on it",
            "default value for column k of table ts depends on sequence ts_k_seq",
        ],
    ),
    ("CREATE TABLE u (a int)", &[]),
    ("CREATE VIEW w AS SELECT a FROM u", &[]),
    ("CREATE VIEW w2 AS SELECT a FROM w", &[]),
    ("CREATE MATERIALIZED VIEW mv AS SELECT a FROM u", &[]),
    (
        "DROP TABLE u",
        &[
            "cannot drop table u because other objects depend on it\nDETAIL:  view w depends on table u\nview w2 depends on view w\nmaterialized view mv depends on table u",
        ],
    ),
    (
        "DROP VIEW w",
        &[
            "cannot drop view w because other objects depend on it",
            "view w2 depends on view w",
        ],
    ),
    (
        "ALTER TABLE u DROP COLUMN a",
        &[
            "cannot drop column a of table u because other objects depend on it\nDETAIL:  view w depends on column a of table u\nview w2 depends on view w\nmaterialized view mv depends on column a of table u",
        ],
    ),
    (
        "SELECT pg_catalog.set_config('search_path', '', false)",
        &[],
    ),
    (
        "DROP TABLE public.u",
        &[
            "cannot drop table public.u because other objects depend on it",
            "view public.w depends on table public.u",
        ],
    ),
    (
        "DROP SEQUENCE public.sq",
        &[
            "cannot drop sequence public.sq because other objects depend on it",
            "default value for column id of table public.ts depends on sequence public.sq",
        ],
    ),
    (
        "SELECT pg_catalog.set_config('search_path', 'public', false)",
        &[],
    ),
    ("CREATE SCHEMA sa", &[]),
    ("CREATE TABLE sa.p (id int PRIMARY KEY)", &[]),
    ("CREATE TABLE sa.c (pid int REFERENCES sa.p)", &[]),
    (
        "DROP TABLE sa.p",
        &[
            "cannot drop table sa.p because other objects depend on it",
            "constraint c_pid_fkey on table sa.c depends on table sa.p",
        ],
    ),
    ("CREATE SCHEMA s", &[]),
    ("CREATE TYPE s.e2 AS ENUM ('y')", &[]),
    ("CREATE VIEW v2 AS SELECT 'y'::s.e2 AS e", &[]),
    ("ALTER TYPE s.e2 RENAME TO e3", &[]),
    ("SELECT * FROM v2", &[]),
    ("DROP TYPE st CASCADE", &[]),
    ("DROP SEQUENCE sq CASCADE", &[]),
    ("DROP TABLE u CASCADE", &[]),
    ("DROP TABLE sa.p CASCADE", &[]),
];

fn one(db: &mut Database, sql: &str) -> String {
    match &db.query(sql).unwrap()[0][0] {
        Value::Text(s) => s.to_string(),
        other => spg_engine::eval::value_to_text(other),
    }
}

#[test]
fn a_drop_in_a_created_database_finds_its_dependents() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE DATABASE x1").unwrap();
    db.execute("SET spg.database = 'x1'").unwrap();
    let mut wrong = Vec::new();
    for (sql, lines) in STEPS {
        match (db.execute(sql), lines.is_empty()) {
            (Ok(_), true) => {}
            (Err(e), false) => {
                let e = e.to_string();
                if let Some(l) = lines.iter().find(|l| !e.contains(*l)) {
                    wrong.push(format!("{sql}: no {l:?} in {e}"));
                }
            }
            (r, _) => wrong.push(format!(
                "{sql}: {:?}",
                r.map(|_| ()).map_err(|e| e.to_string())
            )),
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    let left = "SELECT count(*) FROM pg_class WHERE relname IN ('w', 'w2', 'mv', 'vt')";
    assert_eq!(one(&mut db, left), "0");
    assert_eq!(
        one(
            &mut db,
            "SELECT count(*) FROM pg_type WHERE typname = 'dst'"
        ),
        "0"
    );
    assert_eq!(
        one(
            &mut db,
            "SELECT string_agg(pg_get_expr(adbin, adrelid), ',' ORDER BY adnum) FROM pg_attrdef WHERE adrelid = 'ts'::regclass"
        ),
        "nextval('ts_k_seq'::regclass)"
    );
    assert_eq!(
        one(
            &mut db,
            "SELECT count(*) FROM pg_constraint WHERE conrelid = 'sa.c'::regclass AND contype = 'f'"
        ),
        "0"
    );
}
