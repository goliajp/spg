//! 9.2.0 — collations are catalog objects.
//!
//! `CREATE COLLATION` reported success and made nothing; `COLLATE mycoll`
//! then said the collation does not exist, and so did `DROP COLLATION`.
//! Expected values are PostgreSQL 18.6's for the same statements, on a
//! database whose own collation is `en_US.utf8`, as the published image's
//! is.

use crate::common;
use crate::e2e_drop_column_920::{across_restarts, err, one};
use crate::e2e_error_position_900::{at, field, open, query, refused};
use crate::e2e_table_locks_920::{connect, ok, unique_dir};
use std::net::TcpStream;
use std::path::Path;
use std::process::Child;

/// A server on a locale database, with its address kept beside the data.
pub(crate) fn start_locale(dir: &Path) -> (Child, String) {
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .env("SPG_LC_COLLATE", "en_US.utf8")
        .spawn();
    let addr = addrs.pgwire.expect("pgwire");
    std::fs::write(dir.join("addr"), &addr).unwrap();
    (child, addr)
}

/// `(M, D)` of each NOTICE a statement that succeeds raises.
pub(crate) fn notices(s: &mut TcpStream, sql: &str) -> Vec<(String, String)> {
    let msgs = query(s, sql);
    if let Some(e) = msgs.iter().find(|m| m.ty == b'E') {
        panic!("{sql}: {}", String::from_utf8_lossy(&e.body));
    }
    msgs.iter()
        .filter(|m| m.ty == b'N')
        .map(|m| {
            let get = |c| field(&m.body, c).unwrap_or_default();
            (get(b'M'), get(b'D'))
        })
        .collect()
}

#[test]
fn a_collation_is_made_used_and_kept() {
    let dir = unique_dir();
    let (child, addr) = start_locale(&dir);
    let mut s = connect(&addr);
    for sql in [
        "CREATE SCHEMA s1",
        "CREATE COLLATION c1 (provider = libc, locale = 'C')",
        "CREATE COLLATION cdefen (locale = 'en_US.utf8')",
        "CREATE COLLATION cfromc FROM \"C\"",
        "CREATE COLLATION s1.c2 (provider = libc, locale = 'C')",
        "CREATE COLLATION cbuiltinu (provider = builtin, locale = 'C.UTF-8')",
        "COMMENT ON COLLATION c1 IS 'hello coll'",
        "CREATE TABLE t (x text COLLATE c1)",
        "INSERT INTO t VALUES ('a'), ('B'), ('b'), ('A'), ('_'), ('1')",
        "CREATE TABLE t2 (x text COLLATE s1.c2, y text COLLATE \"C\")",
        "CREATE VIEW vv AS SELECT x COLLATE cfromc AS xx FROM t \
         ORDER BY x COLLATE cdefen DESC NULLS LAST",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        for (sql, want) in [
            (
                "SELECT string_agg(collname || ':' || collnamespace::regnamespace || ':' || \
                 collprovider::text || ':' || collisdeterministic || ':' || collencoding || \
                 ':' || coalesce(collcollate, '-') || ':' || coalesce(colllocale, '-'), ' ' \
                 ORDER BY collname) FROM pg_collation WHERE oid >= 16384",
                "c1:public:c:true:6:C:- c2:s1:c:true:6:C:- \
                 cbuiltinu:public:b:true:6:-:C.UTF-8 cdefen:public:c:true:6:en_US.utf8:- \
                 cfromc:public:c:true:-1:C:-",
            ),
            (
                "SELECT string_agg(x, ',' ORDER BY x), \
                 string_agg(x, ',' ORDER BY x COLLATE cdefen) FROM t",
                "1,A,B,_,a,b|_,1,a,A,b,B",
            ),
            (
                "SELECT 'b' < 'a' COLLATE c1, 'B' < 'a' COLLATE c1, 'B' < 'a' COLLATE cdefen",
                "f|t|f",
            ),
            (
                "SELECT string_agg(attname || '=' || attcollation::regcollation, ',' \
                 ORDER BY attnum) FROM pg_attribute \
                 WHERE attrelid = 't2'::regclass AND attnum > 0",
                "x=s1.c2,y=\"C\"",
            ),
            (
                "SELECT 's1.c2'::regcollation, 'c1'::regcollation, \
                 to_regcollation('c2') IS NULL, to_regcollation('s1.c2'), \
                 pg_collation_for('x' COLLATE c1), pg_collation_for('x' COLLATE s1.c2)",
                "s1.c2|c1|t|s1.c2|c1|s1.c2",
            ),
            (
                "SELECT obj_description(oid, 'pg_collation') FROM pg_collation \
                 WHERE collname = 'c1'",
                "hello coll",
            ),
            (
                "SELECT pg_get_viewdef('vv'::regclass)",
                " SELECT (x COLLATE cfromc) AS xx\n   FROM t\n  \
                 ORDER BY (x COLLATE cdefen) DESC NULLS LAST;",
            ),
            (
                "SELECT pg_collation_is_visible('c1'::regcollation), \
                 pg_collation_is_visible('s1.c2'::regcollation)",
                "t|f",
            ),
        ] {
            assert_eq!(one(s, sql), want, "{sql}");
        }
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_collation_is_refused_as_postgresql_refuses_it() {
    let dir = unique_dir();
    let (mut child, addr) = start_locale(&dir);
    let mut s = connect(&addr);
    for sql in [
        "CREATE SCHEMA s1",
        "CREATE COLLATION c1 (provider = libc, locale = 'C')",
        "CREATE COLLATION cdefen (locale = 'en_US.utf8')",
        "CREATE COLLATION cfromc FROM \"C\"",
        "CREATE COLLATION s1.c2 (provider = libc, locale = 'C')",
        "CREATE TABLE t (x text COLLATE c1)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "CREATE COLLATION c1 (provider = libc, locale = 'C')",
            "42710 collation \"c1\" for encoding \"UTF8\" already exists",
        ),
        (
            "CREATE COLLATION c1 FROM \"C\"",
            "42710 collation \"c1\" already exists",
        ),
        (
            "CREATE COLLATION cbad (provider = libc, locale = 'xx_NOPE')",
            "22023 could not create locale \"xx_NOPE\": No such file or directory",
        ),
        (
            "CREATE COLLATION cnoloc (provider = libc)",
            "42P17 parameter \"lc_collate\" must be specified",
        ),
        (
            "CREATE COLLATION cnoloc3 (provider = icu)",
            "42P17 parameter \"locale\" must be specified",
        ),
        (
            "CREATE COLLATION clibcnd (provider = libc, locale = 'C', deterministic = false)",
            "0A000 nondeterministic collations not supported with this provider",
        ),
        (
            "CREATE COLLATION cbadprov (provider = foo, locale = 'C')",
            "42P17 unrecognized collation provider: foo",
        ),
        (
            "CREATE COLLATION cbadopt (provider = libc, locale = 'C', bogus = 1)",
            "42601 collation attribute \"bogus\" not recognized",
        ),
        (
            "CREATE COLLATION cfrommissing FROM nosuch",
            "42704 collation \"nosuch\" for encoding \"UTF8\" does not exist",
        ),
        (
            "CREATE COLLATION cfromdefault FROM \"default\"",
            "42P17 collation \"default\" cannot be copied",
        ),
        (
            "CREATE COLLATION nosuchschema.cx (provider = libc, locale = 'C')",
            "3F000 schema \"nosuchschema\" does not exist",
        ),
        (
            "CREATE COLLATION cconf (provider = libc, locale = 'C', lc_collate = 'C')",
            "42601 conflicting or redundant options",
        ),
        (
            "CREATE COLLATION cver (provider = libc, locale = 'C', version = '9.9')",
            "XX000 collation \"cver\" has no actual version, but a version was recorded",
        ),
        (
            "SELECT 'x' COLLATE c2",
            "42704 collation \"c2\" for encoding \"UTF8\" does not exist",
        ),
        (
            "SELECT 'x' COLLATE nosuchschema.c2",
            "3F000 schema \"nosuchschema\" does not exist",
        ),
        (
            "ALTER COLLATION cfromc RENAME TO cdefen",
            "42710 collation \"cdefen\" for encoding \"UTF8\" already exists in schema \"public\"",
        ),
        (
            "ALTER COLLATION cfromc OWNER TO nosuchrole",
            "42704 role \"nosuchrole\" does not exist",
        ),
        (
            "ALTER COLLATION nosuch RENAME TO x",
            "42704 collation \"nosuch\" for encoding \"UTF8\" does not exist",
        ),
        (
            "ALTER COLLATION cfromc SET SCHEMA nosuchschema",
            "3F000 schema \"nosuchschema\" does not exist",
        ),
        (
            "DROP COLLATION nosuchcoll",
            "42704 collation \"nosuchcoll\" for encoding \"UTF8\" does not exist",
        ),
        (
            "DROP COLLATION c1",
            "2BP01 cannot drop collation c1 because other objects depend on it",
        ),
        (
            "DROP COLLATION \"C\"",
            "2BP01 cannot drop collation \"C\" because it is required by the database system",
        ),
        (
            "DROP COLLATION ucs_basic",
            "2BP01 cannot drop collation ucs_basic because it is required by the database system",
        ),
        (
            "DROP SCHEMA s1",
            "2BP01 cannot drop schema s1 because other objects depend on it",
        ),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    // the caret: at the COLLATE naming nothing, at the attribute not known
    let mut s = open(&addr);
    for (sql, token) in [
        ("SELECT 'x' COLLATE c2", "COLLATE"),
        ("SELECT 'x' COLLATE nosuchschema.c2", "COLLATE"),
        (
            "CREATE COLLATION cbadopt (provider = libc, locale = 'C', bogus = 1)",
            "bogus",
        ),
    ] {
        let (_, _, position) = refused(&mut s, sql);
        assert_eq!(position, Some(at(sql, token)), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_drop_takes_what_depends_on_the_collation_and_says_so() {
    let dir = unique_dir();
    let (mut child, addr) = start_locale(&dir);
    let mut s = open(&addr);
    for sql in [
        "CREATE SCHEMA s1",
        "CREATE COLLATION cposix (provider = libc, locale = 'POSIX')",
        "CREATE TABLE tv (id int, x text COLLATE cposix)",
        "CREATE VIEW vtv AS SELECT x FROM tv",
        "CREATE COLLATION s1.c2 (locale = 'C')",
        "CREATE TABLE t2 (id int, z text COLLATE s1.c2)",
    ] {
        notices(&mut s, sql);
    }
    let skipped: Vec<String> = notices(
        &mut s,
        "DROP COLLATION IF EXISTS nosuchcoll, s1.nosuchcoll, nosuchschema.nosuchcoll",
    )
    .into_iter()
    .map(|(m, _)| m)
    .collect();
    assert_eq!(
        skipped,
        [
            "collation \"nosuchcoll\" does not exist, skipping",
            "collation \"s1.nosuchcoll\" does not exist, skipping",
            "schema \"nosuchschema\" does not exist, skipping",
        ]
    );
    let msgs = query(&mut s, "DROP COLLATION cposix");
    let e = msgs.iter().find(|m| m.ty == b'E').expect("refused");
    assert_eq!(
        field(&e.body, b'D').as_deref(),
        Some(
            "column x of table tv depends on collation cposix\nview vtv depends on column x of table tv"
        )
    );
    assert_eq!(
        notices(&mut s, "DROP COLLATION cposix CASCADE"),
        [(
            String::from("drop cascades to 2 other objects"),
            String::from("drop cascades to column x of table tv\ndrop cascades to view vtv"),
        )]
    );
    assert_eq!(
        notices(&mut s, "DROP SCHEMA s1 CASCADE"),
        [(
            String::from("drop cascades to 2 other objects"),
            String::from("drop cascades to collation s1.c2\ndrop cascades to column z of table t2"),
        )]
    );
    let mut s = connect(&addr);
    assert_eq!(
        one(
            &mut s,
            "SELECT (SELECT string_agg(attname, ',' ORDER BY attnum) FROM pg_attribute \
             WHERE attrelid = 'tv'::regclass AND attnum > 0 AND NOT attisdropped), \
             (SELECT count(*) FROM pg_class WHERE relname = 'vtv'), \
             (SELECT string_agg(attname, ',' ORDER BY attnum) FROM pg_attribute \
             WHERE attrelid = 't2'::regclass AND attnum > 0 AND NOT attisdropped)"
        ),
        "id|0|id"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_column_follows_its_collation_through_changes() {
    let dir = unique_dir();
    let (mut child, addr) = start_locale(&dir);
    let mut s = open(&addr);
    for sql in [
        "CREATE SCHEMA s1",
        "CREATE COLLATION cfromc FROM \"C\"",
        "CREATE COLLATION cdefen (locale = 'en_US.utf8')",
        "CREATE TABLE u (x text, n int)",
        "ALTER TABLE u ALTER COLUMN x TYPE varchar(20) COLLATE cfromc",
        "ALTER TABLE u ADD COLUMN y text COLLATE cdefen",
        "INSERT INTO u VALUES ('b', 1, 'b'), ('B', 2, 'B'), ('a', 3, 'a')",
        "CREATE TABLE t (x text)",
        "CREATE VIEW vv AS SELECT x COLLATE cfromc AS xx FROM t \
         ORDER BY x COLLATE cdefen DESC NULLS LAST",
    ] {
        notices(&mut s, sql);
    }
    assert_eq!(
        notices(&mut s, "ALTER COLLATION cdefen REFRESH VERSION"),
        [(String::from("version has not changed"), String::new())]
    );
    let mut s = connect(&addr);
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(x, ',' ORDER BY x), string_agg(y, ',' ORDER BY y) FROM u"
        ),
        "B,a,b|a,b,B"
    );
    // a dump reads view definitions with an empty search path
    ok(&mut s, "SET search_path = ''");
    assert_eq!(
        one(&mut s, "SELECT pg_get_viewdef('public.vv'::regclass)"),
        " SELECT (x COLLATE public.cfromc) AS xx\n   FROM public.t\n  \
         ORDER BY (x COLLATE public.cdefen) DESC NULLS LAST;"
    );
    ok(&mut s, "RESET search_path");
    for sql in [
        "ALTER COLLATION cfromc RENAME TO cf2",
        "ALTER COLLATION cf2 SET SCHEMA s1",
        "CREATE COLLATION s1.cdefen (locale = 'en_US.utf8')",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT string_agg(attname || '=' || attcollation::regcollation, ',' \
             ORDER BY attnum) FROM pg_attribute WHERE attrelid = 'u'::regclass \
             AND attname IN ('x', 'y')",
            "x=s1.cf2,y=cdefen",
        ),
        ("SELECT pg_collation_for(x) FROM u LIMIT 1", "s1.cf2"),
        // the bare name finds public's, so s1's is written with its schema
        (
            "SELECT 's1.cdefen'::regcollation::text, 'cdefen'::regcollation::text",
            "s1.cdefen|cdefen",
        ),
        ("SELECT string_agg(x, ',' ORDER BY x) FROM u", "B,a,b"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
