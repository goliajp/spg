use crate::common::ChildGuard;
use crate::e2e_database_names_920::login;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, q, unique_dir};

fn verify(database: Option<&str>, schema: &str) {
    let dir = unique_dir();
    let (child, mut client) = start(&dir);
    let _child = ChildGuard(child);
    if let Some(database) = database {
        ok(&mut client, &format!("CREATE DATABASE {database}"));
        let addr = std::fs::read_to_string(dir.join("addr")).unwrap();
        client = login(&addr, Some(database)).unwrap();
    }
    ok(&mut client, "CREATE SCHEMA s");
    ok(&mut client, &format!("SET search_path = {schema}"));

    for (sql, expected) in [
        ("CREATE TABLE cw (id serial PRIMARY KEY, v text)", None),
        ("INSERT INTO cw (v) VALUES ('a')", None),
        ("SELECT currval('cw_id_seq')", Some("1")),
        (
            "SELECT currval(pg_get_serial_sequence('cw','id')), lastval()",
            Some("1|1"),
        ),
        ("INSERT INTO cw (v) VALUES ('b') RETURNING id", Some("2")),
        ("SELECT nextval('cw_id_seq')", Some("3")),
        ("INSERT INTO cw (v) VALUES ('c') RETURNING id", Some("4")),
        ("SELECT currval('cw_id_seq'), lastval()", Some("4|4")),
        (
            "SELECT setval('cw_id_seq', 8, false), currval('cw_id_seq')",
            Some("8|4"),
        ),
        ("INSERT INTO cw (v) VALUES ('d') RETURNING id", Some("8")),
        ("SELECT currval('cw_id_seq'), lastval()", Some("8|8")),
        (
            "CREATE TABLE ci (id int GENERATED ALWAYS AS IDENTITY, v text)",
            None,
        ),
        ("INSERT INTO ci (v) VALUES ('a'), ('b')", None),
        (
            "SELECT currval('ci_id_seq'), currval(pg_get_serial_sequence('ci','id')), lastval()",
            Some("2|2|2"),
        ),
    ] {
        let rows = q(&mut client, sql)
            .unwrap_or_else(|error| panic!("{database:?}.{schema}: {sql}: {error}"));
        let expected: Vec<_> = expected.into_iter().collect();
        assert_eq!(rows, expected, "{database:?}.{schema}: {sql}");
    }
}

#[test]
fn default_database_public_schema() {
    verify(None, "public");
}

#[test]
fn default_database_named_schema() {
    verify(None, "s");
}

#[test]
fn named_database_public_schema() {
    verify(Some("made"), "public");
}

#[test]
fn named_database_named_schema() {
    verify(Some("made"), "s");
}
