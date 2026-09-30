//! 9.2.0 — a superuser changes a built-in object.
//!
//! PostgreSQL lets a superuser remap, rename, move or drop the built-in
//! text search configurations (all but the pinned `simple`), and rename or
//! move the built-in conversions (all pinned); SPG refused every one.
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

#[test]
fn a_built_in_conversion_changes_as_postgresql_lets_a_superuser() {
    let dir = unique_dir();
    let (child, addr) = start_locale(&dir);
    let mut s = open(&addr);
    for sql in [
        "CREATE SCHEMA cvs",
        "ALTER CONVERSION utf8_to_iso_8859_1 RENAME TO cv_x",
        "ALTER CONVERSION cv_x SET SCHEMA public",
        "CREATE CONVERSION utf8_to_iso_8859_1 FOR 'UTF8' TO 'LATIN1' FROM utf8_to_iso8859_1",
        "ALTER CONVERSION utf8_to_koi8_r RENAME TO cv_y",
        "ALTER CONVERSION cv_y SET SCHEMA cvs",
        "ALTER CONVERSION utf8_to_iso_8859_2 RENAME TO cv_q",
        "ALTER CONVERSION cv_q SET SCHEMA public",
        "ALTER CONVERSION public.cv_q SET SCHEMA pg_catalog",
        "CREATE CONVERSION pg_catalog.cv_new FOR 'UTF8' TO 'LATIN2' FROM utf8_to_iso8859",
    ] {
        notices(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        let rows = "SELECT string_agg(conname || ':' || connamespace::regnamespace || ':' || \
                    (oid < 12000) || ':' || pg_conversion_is_visible(oid) || ':' || \
                    coalesce(obj_description(oid, 'pg_conversion'), '-'), ' ' ORDER BY conname) \
                    FROM pg_conversion WHERE conname ~ '^(cv_|utf8_to_(iso_8859_[12]|koi8_r)$)'";
        assert_eq!(
            one(s, rows),
            "cv_new:pg_catalog:false:true:- cv_q:pg_catalog:true:true:conversion for UTF8 to \
             LATIN2 cv_x:public:true:true:conversion for UTF8 to LATIN1 cv_y:cvs:true:false:\
             conversion for UTF8 to KOI8R utf8_to_iso_8859_1:public:false:true:-"
        );
        assert_eq!(
            one(
                s,
                "SELECT conname, condefault::text FROM pg_conversion WHERE oid = 4519"
            ),
            "cv_x|true"
        );
        for (sql, want) in [
            (
                "ALTER CONVERSION utf8_to_koi8_r RENAME TO z",
                "42704 conversion \"utf8_to_koi8_r\" does not exist",
            ),
            (
                "ALTER CONVERSION cv_new RENAME TO cv_q",
                "42710 conversion \"cv_q\" already exists in schema \"pg_catalog\"",
            ),
            (
                "ALTER CONVERSION cv_new RENAME TO utf8_to_windows_1251",
                "42710 conversion \"utf8_to_windows_1251\" already exists in schema \
                 \"pg_catalog\"",
            ),
            (
                "CREATE CONVERSION pg_catalog.utf8_to_iso_8859_3 FOR 'UTF8' TO 'LATIN3' \
                 FROM utf8_to_iso8859",
                "42710 conversion \"utf8_to_iso_8859_3\" already exists",
            ),
            (
                "CREATE CONVERSION c1 FOR 'UTF8' TO 'KOI8R' FROM utf8_to_iso8859",
                "XX000 unexpected encoding ID 22 for ISO 8859 character sets",
            ),
            (
                "CREATE CONVERSION c1 FOR 'KOI8R' TO 'UTF8' FROM win_to_utf8",
                "XX000 unexpected encoding ID 22 for WIN character sets",
            ),
            (
                "CREATE CONVERSION c1 FOR 'LATIN1' TO 'UTF8' FROM utf8_to_iso8859",
                "XX000 expected source encoding \"UTF8\", but got \"LATIN1\"",
            ),
            (
                "DROP CONVERSION public.cv_x",
                "2BP01 cannot drop conversion cv_x because it is required by the database \
                 system",
            ),
            (
                "DROP CONVERSION cvs.cv_y",
                "2BP01 cannot drop conversion cvs.cv_y because it is required by the database \
                 system",
            ),
            (
                "DROP SCHEMA cvs CASCADE",
                "2BP01 cannot drop conversion cvs.cv_y because it is required by the database \
                 system",
            ),
        ] {
            assert_eq!(err(s, sql), want, "{sql}");
        }
    });
    let mut s = connect(&std::fs::read_to_string(dir.join("addr")).unwrap());
    ok(&mut s, "DROP CONVERSION cv_new");
    assert_eq!(one(&mut s, "SELECT count(*) FROM pg_conversion"), "129");
    child.kill().unwrap();
    child.wait().unwrap();
}
