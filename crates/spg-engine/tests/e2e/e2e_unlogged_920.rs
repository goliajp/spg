//! 9.2.0 — UNLOGGED tables and sequences, recorded and reported as on
//! PostgreSQL 18.6: `relpersistence` is `u` for the table, its indexes and
//! the sequences it owns; `SET LOGGED` / `SET UNLOGGED` change them; the
//! foreign keys between permanent and unlogged tables, temporary and
//! partitioned tables, views and publications are refused as PostgreSQL
//! refuses them. The rows of an unlogged table are logged and recovered
//! like any table's.
//!
//! Each statement's expected text is PostgreSQL 18.6's output for it, as
//! psql prints it unaligned: rows `|`-joined with `t` / `f` and NULL empty,
//! an error as `ERROR:  <SQLSTATE>: <message>`, a command by its tag.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn shown(v: &Value<'_>) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => String::from(if *b { "t" } else { "f" }),
        other => spg_engine::eval::value_to_text(other),
    }
}

/// The message, without the object fields the wire sends apart.
fn text(msg: &str) -> String {
    msg.split('\n')
        .map(|l| spg_engine::error_fields::take_named(l).0)
        .collect::<Vec<_>>()
        .join("\n")
}

fn run(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows
            .iter()
            .map(|r| r.values.iter().map(shown).collect::<Vec<_>>().join("|"))
            .collect::<Vec<_>>()
            .join("\n"),
        Ok(_) => String::new(),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            let msg = msg.strip_prefix("parse: ").unwrap_or(&msg).to_string();
            format!("ERROR:  {code}: {}", text(&msg))
        }
    }
}

fn replay(cases: &[(&str, &str)]) -> Engine {
    let mut e = Engine::new();
    for (sql, want) in cases {
        let got = run(&mut e, sql);
        let tag = want.starts_with(|c: char| c.is_ascii_uppercase())
            && want
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == ' ');
        if tag {
            assert!(!got.starts_with("ERROR"), "{sql}: {got}");
        } else {
            assert_eq!(&got, want, "{sql}");
        }
    }
    e
}

#[test]
fn unlogged_relations_read_as_postgres() {
    replay(UNLOGGED);
    replay(UNLOGGED2);
    replay(UNLOGGED3);
    replay(UNLOGPUB);
    replay(UNLOGGED4);
}

/// Persistence outlives a restart.
#[test]
fn persistence_comes_back_from_a_snapshot() {
    let mut e = Engine::new();
    for sql in [
        "CREATE UNLOGGED TABLE ut (a int PRIMARY KEY, s serial)",
        "CREATE UNLOGGED SEQUENCE us",
        "CREATE TABLE lt (a int)",
        "INSERT INTO ut (a) VALUES (1)",
    ] {
        e.execute(sql).unwrap();
    }
    let ask = "SELECT relname, relpersistence FROM pg_class \
               WHERE relname IN ('ut', 'ut_pkey', 'ut_s_seq', 'us', 'lt') ORDER BY 1";
    let before = run(&mut e, ask);
    assert_eq!(before, "lt|p\nus|u\nut|u\nut_pkey|u\nut_s_seq|u");
    let mut back = Engine::restore_envelope(&e.snapshot()).unwrap();
    assert_eq!(run(&mut back, ask), before);
    assert_eq!(run(&mut back, "SELECT a FROM ut"), "1");
}

/// The schema, table and constraint a refusal concerns ride with it.
#[test]
fn a_refused_persistence_change_names_its_objects() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE p (a int PRIMARY KEY)",
        "CREATE UNLOGGED TABLE u (a int PRIMARY KEY, b int REFERENCES p)",
        "CREATE UNLOGGED TABLE u2 (a int REFERENCES u)",
    ] {
        e.execute(sql).unwrap();
    }
    let err = e.execute("ALTER TABLE u2 SET LOGGED").unwrap_err();
    let (_, msg) = spg_engine::sqlstate::error_to_wire(&err);
    let (_, f) = spg_engine::error_fields::take_named(&msg);
    assert_eq!(
        (
            f.schema.as_deref(),
            f.table.as_deref(),
            f.constraint.as_deref()
        ),
        (Some("public"), Some("u2"), Some("u2_a_fkey"))
    );
}

const UNLOGGED: &[(&str, &str)] = &[
    (
        "CREATE UNLOGGED TABLE ut (a int PRIMARY KEY, b text)",
        "CREATE TABLE",
    ),
    ("CREATE INDEX ut_b ON ut (b)", "CREATE INDEX"),
    ("CREATE TABLE lt (a int)", "CREATE TABLE"),
    ("CREATE UNLOGGED SEQUENCE us", "CREATE SEQUENCE"),
    (
        "SELECT relname, relpersistence FROM pg_class WHERE relname IN ('ut', 'ut_pkey', 'ut_b', 'lt', 'us') ORDER BY 1",
        "lt|p\nus|u\nut|u\nut_b|u\nut_pkey|u",
    ),
    ("ALTER TABLE lt SET UNLOGGED", "ALTER TABLE"),
    ("ALTER TABLE ut SET LOGGED", "ALTER TABLE"),
    (
        "SELECT relname, relpersistence FROM pg_class WHERE relname IN ('ut', 'ut_pkey', 'ut_b', 'lt') ORDER BY 1",
        "lt|u\nut|p\nut_b|p\nut_pkey|p",
    ),
    ("ALTER SEQUENCE us SET LOGGED", "ALTER SEQUENCE"),
    (
        "SELECT relpersistence FROM pg_class WHERE relname = 'us'",
        "p",
    ),
    ("CREATE TABLE lt2 (a int PRIMARY KEY)", "CREATE TABLE"),
    (
        "CREATE UNLOGGED TABLE ut3 (a int REFERENCES lt2)",
        "CREATE TABLE",
    ),
    (
        "CREATE TABLE lt3 (a int REFERENCES ut3)",
        "ERROR:  42P16: constraints on permanent tables may reference only permanent tables",
    ),
    ("CREATE UNLOGGED TABLE ut4 (a int)", "CREATE TABLE"),
    ("CREATE TEMP TABLE tt (a int)", "CREATE TABLE"),
    (
        "ALTER TABLE tt SET UNLOGGED",
        "ERROR:  42P16: cannot change logged status of table \"tt\" because it is temporary",
    ),
    (
        "CREATE UNLOGGED VIEW uv AS SELECT 1",
        "ERROR:  42601: views cannot be unlogged because they do not have storage",
    ),
    (
        "CREATE UNLOGGED MATERIALIZED VIEW umv AS SELECT 1",
        "ERROR:  0A000: materialized views cannot be unlogged",
    ),
    (
        "CREATE TABLE pt (a int) PARTITION BY RANGE (a)",
        "CREATE TABLE",
    ),
    (
        "CREATE UNLOGGED TABLE pt1 PARTITION OF pt FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE",
    ),
    (
        "CREATE UNLOGGED TABLE upt (a int) PARTITION BY RANGE (a)",
        "ERROR:  0A000: partitioned tables cannot be unlogged",
    ),
    (
        "SELECT relname, relpersistence FROM pg_class WHERE relname IN ('lt', 'ut3', 'ut4', 'pt1', 'umv') ORDER BY 1",
        "lt|u\npt1|u\nut3|u\nut4|u",
    ),
    (
        "SELECT table_name, table_type FROM information_schema.tables WHERE table_name IN ('ut', 'lt') ORDER BY 1",
        "lt|BASE TABLE\nut|BASE TABLE",
    ),
];

const UNLOGGED2: &[(&str, &str)] = &[
    ("CREATE TABLE p (a int PRIMARY KEY)", "CREATE TABLE"),
    (
        "CREATE UNLOGGED TABLE u (a int PRIMARY KEY, b int REFERENCES p)",
        "CREATE TABLE",
    ),
    (
        "CREATE UNLOGGED TABLE u2 (a int REFERENCES u)",
        "CREATE TABLE",
    ),
    (
        "ALTER TABLE u2 SET LOGGED",
        "ERROR:  42P16: could not change table \"u2\" to logged because it references unlogged table \"u\"",
    ),
    ("ALTER TABLE p SET UNLOGGED", "ALTER TABLE"),
    (
        "ALTER TABLE u SET LOGGED",
        "ERROR:  42P16: could not change table \"u\" to logged because it references unlogged table \"p\"",
    ),
    ("ALTER TABLE u SET UNLOGGED", "ALTER TABLE"),
    ("ALTER TABLE u SET UNLOGGED", "ALTER TABLE"),
    (
        "CREATE TABLE pt (a int) PARTITION BY RANGE (a)",
        "CREATE TABLE",
    ),
    (
        "ALTER TABLE pt SET UNLOGGED",
        "ERROR:  42809: ALTER action SET UNLOGGED cannot be performed on relation \"pt\"\nDETAIL:  This operation is not supported for partitioned tables.",
    ),
    (
        "CREATE UNLOGGED TABLE us (id serial, g int GENERATED ALWAYS AS IDENTITY)",
        "CREATE TABLE",
    ),
    (
        "SELECT relname, relpersistence FROM pg_class WHERE relname LIKE 'us%' ORDER BY 1",
        "us|u\nus_g_seq|u\nus_id_seq|u\nusage_privileges|p\nuser_defined_types|p\nuser_mapping_options|p\nuser_mappings|p",
    ),
    ("ALTER TABLE us SET LOGGED", "ALTER TABLE"),
    (
        "SELECT relname, relpersistence FROM pg_class WHERE relname LIKE 'us%' ORDER BY 1",
        "us|p\nus_g_seq|p\nus_id_seq|p\nusage_privileges|p\nuser_defined_types|p\nuser_mapping_options|p\nuser_mappings|p",
    ),
    ("CREATE UNLOGGED TABLE ct AS SELECT 1 AS x", "SELECT 1"),
    ("SELECT 1 AS y INTO UNLOGGED si", "SELECT 1"),
    (
        "SELECT relname, relpersistence FROM pg_class WHERE relname IN ('ct', 'si') ORDER BY 1",
        "ct|u\nsi|u",
    ),
    (
        "CREATE UNLOGGED TABLE IF NOT EXISTS ct (x int)",
        "CREATE TABLE",
    ),
    (
        "CREATE UNLOGGED TABLE lk (LIKE u INCLUDING ALL)",
        "CREATE TABLE",
    ),
    (
        "SELECT relpersistence FROM pg_class WHERE relname = 'lk'",
        "u",
    ),
    ("CREATE TABLE inh (c int) INHERITS (u)", "CREATE TABLE"),
    (
        "SELECT relpersistence FROM pg_class WHERE relname = 'inh'",
        "p",
    ),
    (
        "CREATE UNLOGGED SEQUENCE IF NOT EXISTS us2",
        "CREATE SEQUENCE",
    ),
    ("ALTER SEQUENCE us2 SET UNLOGGED", "ALTER SEQUENCE"),
    (
        "ALTER TABLE u ALTER COLUMN a SET DATA TYPE bigint",
        "ALTER TABLE",
    ),
    (
        "SELECT relname, relpersistence FROM pg_class WHERE relname IN ('u', 'u_pkey') ORDER BY 1",
        "u|u\nu_pkey|u",
    ),
];

const UNLOGGED3: &[(&str, &str)] = &[
    ("SET client_min_messages = error", "SET"),
    ("CREATE TABLE p (a int PRIMARY KEY)", "CREATE TABLE"),
    ("CREATE TABLE q (a int REFERENCES p)", "CREATE TABLE"),
    (
        "ALTER TABLE p SET UNLOGGED",
        "ERROR:  42P16: could not change table \"p\" to unlogged because it references logged table \"q\"",
    ),
    ("ALTER TABLE q SET UNLOGGED", "ALTER TABLE"),
    ("CREATE TABLE r (a int PRIMARY KEY)", "CREATE TABLE"),
    ("CREATE PUBLICATION pr FOR TABLE r", "CREATE PUBLICATION"),
    (
        "ALTER TABLE r SET UNLOGGED",
        "ERROR:  55000: cannot change table \"r\" to unlogged because it is part of a publication\nDETAIL:  Unlogged relations cannot be replicated.",
    ),
    ("CREATE TABLE r2 (a int)", "CREATE TABLE"),
    (
        "CREATE PUBLICATION pall FOR ALL TABLES",
        "CREATE PUBLICATION",
    ),
    ("ALTER TABLE r2 SET UNLOGGED", "ALTER TABLE"),
    (
        "SELECT relname, relpersistence FROM pg_class WHERE relname IN ('p','q','r','r2') ORDER BY 1",
        "p|p\nq|u\nr|p\nr2|u",
    ),
    (
        "SELECT tablename FROM pg_publication_tables WHERE pubname = 'pall' ORDER BY 1",
        "p\nr",
    ),
];

const UNLOGPUB: &[(&str, &str)] = &[
    ("SET client_min_messages = error", "SET"),
    ("CREATE UNLOGGED TABLE ut (a int)", "CREATE TABLE"),
    ("CREATE TABLE t (a int)", "CREATE TABLE"),
    (
        "CREATE PUBLICATION e34 FOR TABLE ut",
        "ERROR:  22023: cannot add relation \"ut\" to publication\nDETAIL:  This operation is not supported for unlogged tables.",
    ),
    (
        "CREATE PUBLICATION e30 FOR TABLES IN SCHEMA public",
        "CREATE PUBLICATION",
    ),
    ("CREATE PUBLICATION ea FOR ALL TABLES", "CREATE PUBLICATION"),
    (
        "SELECT pubname, tablename FROM pg_publication_tables ORDER BY 1, 2",
        "e30|t\nea|t",
    ),
    (
        "SELECT pg_relation_is_publishable('ut'::regclass), pg_relation_is_publishable('t'::regclass)",
        "f|t",
    ),
    ("ALTER TABLE t SET UNLOGGED", "ALTER TABLE"),
    (
        "SELECT pubname, tablename FROM pg_publication_tables ORDER BY 1, 2",
        "",
    ),
    ("ALTER TABLE t SET LOGGED", "ALTER TABLE"),
    ("CREATE PUBLICATION e35 FOR TABLE t", "CREATE PUBLICATION"),
    (
        "ALTER PUBLICATION e35 ADD TABLE ut",
        "ERROR:  22023: cannot add relation \"ut\" to publication\nDETAIL:  This operation is not supported for unlogged tables.",
    ),
    (
        "ALTER TABLE t SET UNLOGGED",
        "ERROR:  55000: cannot change table \"t\" to unlogged because it is part of a publication\nDETAIL:  Unlogged relations cannot be replicated.",
    ),
];

const UNLOGGED4: &[(&str, &str)] = &[
    (
        "CREATE UNLOGGED TABLE up (a int PRIMARY KEY)",
        "CREATE TABLE",
    ),
    ("CREATE TABLE perm (a int)", "CREATE TABLE"),
    (
        "ALTER TABLE perm ADD FOREIGN KEY (a) REFERENCES up (a)",
        "ERROR:  42P16: constraints on permanent tables may reference only permanent tables",
    ),
    ("CREATE UNLOGGED TABLE u2 (a int)", "CREATE TABLE"),
    (
        "ALTER TABLE u2 ADD FOREIGN KEY (a) REFERENCES up (a)",
        "ALTER TABLE",
    ),
    (
        "ALTER TABLE u2 SET LOGGED",
        "ERROR:  42P16: could not change table \"u2\" to logged because it references unlogged table \"up\"",
    ),
];
