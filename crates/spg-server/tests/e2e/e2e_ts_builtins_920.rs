//! 9.2.0 — a superuser changes a built-in text search configuration.
//!
//! PostgreSQL lets a superuser remap, rename, move or drop the built-in
//! configurations (all but the pinned `simple`); SPG refused every one.
//! Expected values are PostgreSQL 18.6's for the same statements.

use crate::e2e_collations_920::{notices, start_locale};
use crate::e2e_drop_column_920::{across_restarts, err, one};
use crate::e2e_error_position_900::{field, open, query};
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

#[test]
fn a_built_in_configuration_changes_as_postgresql_lets_a_superuser() {
    let dir = unique_dir();
    let (child, addr) = start_locale(&dir);
    let mut s = open(&addr);
    for sql in [
        "CREATE SCHEMA s1",
        "ALTER TEXT SEARCH CONFIGURATION english ALTER MAPPING FOR asciiword WITH simple",
        "ALTER TEXT SEARCH CONFIGURATION german RENAME TO ger",
        "ALTER TEXT SEARCH CONFIGURATION ger SET SCHEMA s1",
        "ALTER TEXT SEARCH CONFIGURATION s1.ger DROP MAPPING FOR asciiword",
        "ALTER TEXT SEARCH CONFIGURATION simple ADD MAPPING FOR tag WITH simple",
        "CREATE TABLE d (t text)",
        "CREATE INDEX d_i ON d USING gin (to_tsvector('french', t))",
    ] {
        notices(&mut s, sql);
    }
    let msgs = query(&mut s, "DROP TEXT SEARCH CONFIGURATION french");
    let e = msgs.iter().find(|m| m.ty == b'E').expect("refused");
    assert_eq!(
        field(&e.body, b'D').as_deref(),
        Some("index d_i depends on text search configuration french")
    );
    assert_eq!(
        notices(&mut s, "DROP TEXT SEARCH CONFIGURATION french CASCADE"),
        [(String::from("drop cascades to index d_i"), String::new())]
    );
    let mut child = across_restarts(&dir, child, |s| {
        for (sql, want) in [
            (
                "SELECT to_tsvector('english', 'The running dogs'), \
                 to_tsvector('The running dogs')",
                "'dogs':3 'running':2 'the':1|'dogs':3 'running':2 'the':1",
            ),
            (
                "SELECT string_agg(cfgname || ':' || cfgnamespace::regnamespace || ':' || oid, \
                 ' ' ORDER BY cfgname) FROM pg_ts_config \
                 WHERE cfgname IN ('english', 'ger', 'german', 'simple', 'french')",
                "english:pg_catalog:13184 ger:s1:13192 simple:pg_catalog:3748",
            ),
            (
                "SELECT count(*) FROM pg_ts_config_map WHERE mapcfg = 'english'::regconfig",
                "19",
            ),
            (
                "SELECT to_tsvector('s1.ger', 'Häuser und Katzen'), 's1.ger'::regconfig::oid",
                "'haus':1|13192",
            ),
            (
                "SELECT to_tsvector('simple', '<b>x</b>')",
                "'</b>':3 '<b>':1 'x':2",
            ),
        ] {
            assert_eq!(one(s, sql), want, "{sql}");
        }
        for sql in [
            "SELECT to_tsvector('german', 'x')",
            "SELECT to_tsvector('french', 'x')",
        ] {
            assert!(
                err(s, sql).starts_with("42704 text search configuration"),
                "{sql}"
            );
        }
    });
    let mut s = connect(&std::fs::read_to_string(dir.join("addr")).unwrap());
    assert_eq!(
        err(&mut s, "DROP TEXT SEARCH CONFIGURATION simple"),
        "2BP01 cannot drop text search configuration simple because it is required by the \
         database system"
    );
    ok(&mut s, "DROP TEXT SEARCH CONFIGURATION s1.ger");
    ok(&mut s, "SET default_text_search_config = 'english'");
    assert_eq!(
        one(&mut s, "SHOW default_text_search_config"),
        "pg_catalog.english"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
