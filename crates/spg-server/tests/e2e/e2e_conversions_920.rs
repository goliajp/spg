//! 9.2.0 — encoding conversions are catalog objects.
//!
//! `CREATE CONVERSION` reported success and made nothing, `pg_conversion`
//! was empty where PostgreSQL lists 128, `DROP CONVERSION` said every
//! conversion does not exist, the functions behind the built-in ones were
//! not in `pg_proc`, and an encoding named any other way than its exact
//! name (`latin-1`, `unicode`, `win932`) was unknown. Expected values are
//! PostgreSQL 18.6's for the same statements.

use crate::e2e_drop_column_920::{across_restarts, err, one, start};
use crate::e2e_error_position_900::{field, open, query};
use crate::e2e_table_locks_920::{ok, spawn, unique_dir};
use std::net::TcpStream;

/// The NOTICEs a statement that succeeds raises.
fn notices(s: &mut TcpStream, sql: &str) -> Vec<String> {
    let msgs = query(s, sql);
    if let Some(e) = msgs.iter().find(|m| m.ty == b'E') {
        panic!("{sql}: {}", String::from_utf8_lossy(&e.body));
    }
    msgs.iter()
        .filter(|m| m.ty == b'N')
        .filter_map(|m| field(&m.body, b'M'))
        .collect()
}

#[test]
fn a_conversion_is_made_found_changed_and_kept() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA cs",
        "CREATE CONVERSION c1 FOR 'LATIN1' TO 'UTF8' FROM iso8859_1_to_utf8",
        "CREATE DEFAULT CONVERSION cs.cd FOR 'latin-1' TO 'Unicode' \
         FROM pg_catalog.iso8859_1_to_utf8",
        "COMMENT ON CONVERSION c1 IS 'hi'",
        "ALTER CONVERSION c1 RENAME TO c2",
        "CREATE ROLE rr",
        "ALTER CONVERSION c2 OWNER TO rr",
        "BEGIN",
        "CREATE CONVERSION ct FOR 'LATIN1' TO 'UTF8' FROM iso8859_1_to_utf8",
        "ROLLBACK",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        for (sql, want) in [
            (
                "SELECT string_agg(conname || ':' || connamespace::regnamespace || ':' || \
                 conforencoding || ':' || contoencoding || ':' || conproc || ':' || condefault, \
                 ',' ORDER BY conname) FROM pg_conversion WHERE oid >= 16384",
                "c2:public:8:6:iso8859_1_to_utf8:false,cd:cs:8:6:iso8859_1_to_utf8:true",
            ),
            (
                "SELECT conowner::regrole, obj_description(oid, 'pg_conversion'), \
                 pg_conversion_is_visible(oid) FROM pg_conversion WHERE conname = 'c2'",
                "rr|hi|t",
            ),
            (
                "SELECT pg_conversion_is_visible(oid) FROM pg_conversion WHERE conname = 'cd'",
                "f",
            ),
        ] {
            assert_eq!(one(s, sql), want, "{sql}");
        }
    });
    let mut s = crate::e2e_drop_column_920::reconnect(&dir);
    // the same name in two schemas: the first on the path is the visible one
    for sql in [
        "CREATE CONVERSION dup FOR 'LATIN1' TO 'UTF8' FROM iso8859_1_to_utf8",
        "CREATE CONVERSION cs.dup FOR 'LATIN1' TO 'UTF8' FROM iso8859_1_to_utf8",
    ] {
        ok(&mut s, sql);
    }
    let visible = "SELECT string_agg(connamespace::regnamespace || '=' || \
                   pg_conversion_is_visible(oid), ',' ORDER BY connamespace::regnamespace::text) \
                   FROM pg_conversion WHERE conname = 'dup'";
    assert_eq!(one(&mut s, visible), "cs=false,public=true");
    ok(&mut s, "SET search_path = cs, public");
    assert_eq!(one(&mut s, visible), "cs=true,public=false");
    ok(&mut s, "RESET search_path");
    ok(&mut s, "DROP CONVERSION public.dup");
    ok(&mut s, "ALTER CONVERSION c2 SET SCHEMA cs");
    assert_eq!(
        one(
            &mut s,
            "SELECT connamespace::regnamespace FROM pg_conversion WHERE conname = 'c2'"
        ),
        "cs"
    );
    assert_eq!(
        err(&mut s, "DROP SCHEMA cs"),
        "2BP01 cannot drop schema cs because other objects depend on it"
    );
    ok(&mut s, "DROP SCHEMA cs CASCADE");
    assert_eq!(
        one(
            &mut s,
            "SELECT count(*) FROM pg_conversion WHERE oid >= 16384"
        ),
        "0"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_conversion_is_refused_as_postgresql_refuses_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA cs2",
        "CREATE CONVERSION c1 FOR 'LATIN1' TO 'UTF8' FROM iso8859_1_to_utf8",
        "CREATE CONVERSION cs2.c1 FOR 'LATIN1' TO 'UTF8' FROM iso8859_1_to_utf8",
        "CREATE DEFAULT CONVERSION c3 FOR 'LATIN1' TO 'UTF8' FROM iso8859_1_to_utf8",
        // to the schema it is in: nothing to do
        "ALTER CONVERSION c3 SET SCHEMA public",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "ALTER CONVERSION c1 SET SCHEMA cs2",
            "42710 conversion \"c1\" already exists in schema \"cs2\"",
        ),
        (
            "CREATE CONVERSION public.c1 FOR 'LATIN1' TO 'UTF8' FROM iso8859_1_to_utf8",
            "42710 conversion \"c1\" already exists",
        ),
        (
            "CREATE CONVERSION c2 FOR 'UTF8' TO 'LATIN1' FROM iso8859_1_to_utf8",
            "XX000 expected source encoding \"LATIN1\", but got \"UTF8\"",
        ),
        (
            "CREATE CONVERSION c2 FOR 'LATIN1' TO 'LATIN2' FROM iso8859_1_to_utf8",
            "XX000 expected destination encoding \"UTF8\", but got \"LATIN2\"",
        ),
        (
            "CREATE CONVERSION c2 FOR 'NOSUCH' TO 'UTF8' FROM iso8859_1_to_utf8",
            "42704 source encoding \"NOSUCH\" does not exist",
        ),
        (
            "CREATE CONVERSION c2 FOR 'SQL_ASCII' TO 'nosuch' FROM iso8859_1_to_utf8",
            "42704 destination encoding \"nosuch\" does not exist",
        ),
        (
            "CREATE CONVERSION c2 FOR 'SQL_ASCII' TO 'UTF8' FROM iso8859_1_to_utf8",
            "42P17 encoding conversion to or from \"SQL_ASCII\" is not supported",
        ),
        (
            "CREATE CONVERSION c2 FOR 'LATIN1' TO 'UTF8' FROM upper",
            "42883 function upper(integer, integer, cstring, internal, integer, boolean) \
             does not exist",
        ),
        (
            "CREATE CONVERSION c2 FOR 'LATIN1' TO 'UTF8' FROM public.iso8859_1_to_utf8",
            "42883 function public.iso8859_1_to_utf8(integer, integer, cstring, internal, \
             integer, boolean) does not exist",
        ),
        (
            "CREATE CONVERSION nosch.c2 FOR 'LATIN1' TO 'UTF8' FROM iso8859_1_to_utf8",
            "3F000 schema \"nosch\" does not exist",
        ),
        (
            "CREATE DEFAULT CONVERSION c4 FOR 'LATIN1' TO 'UTF8' FROM iso8859_1_to_utf8",
            "42710 default conversion for LATIN1 to UTF8 already exists",
        ),
        (
            "ALTER CONVERSION c3 RENAME TO c1",
            "42710 conversion \"c1\" already exists in schema \"public\"",
        ),
        (
            "ALTER CONVERSION c3 OWNER TO nosuchrole",
            "42704 role \"nosuchrole\" does not exist",
        ),
        (
            "ALTER CONVERSION nosuch OWNER TO CURRENT_USER",
            "42704 conversion \"nosuch\" does not exist",
        ),
        (
            "ALTER CONVERSION c3 SET SCHEMA nosch",
            "3F000 schema \"nosch\" does not exist",
        ),
        (
            "COMMENT ON CONVERSION nosuch IS 'hi'",
            "42704 conversion \"nosuch\" does not exist",
        ),
        (
            "DROP CONVERSION c3, nosuch",
            "42704 conversion \"nosuch\" does not exist",
        ),
        (
            "DROP CONVERSION utf8_to_iso_8859_1",
            "2BP01 cannot drop conversion utf8_to_iso_8859_1 because it is required by the \
             database system",
        ),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    // the failed DROP took nothing; a name given twice is one object
    let c3 = "SELECT count(*) FROM pg_conversion WHERE conname = 'c3'";
    assert_eq!(one(&mut s, c3), "1");
    ok(&mut s, "DROP CONVERSION c3, c3");
    assert_eq!(one(&mut s, c3), "0");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_drop_that_finds_nothing_skips_with_postgresqls_words() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let mut s = open(&addr);
    notices(&mut s, "CREATE SCHEMA cs2");
    assert_eq!(
        notices(
            &mut s,
            "DROP CONVERSION IF EXISTS nosuch, cs2.nosuch2, nosch.x"
        ),
        [
            "conversion \"nosuch\" does not exist, skipping",
            "conversion \"cs2.nosuch2\" does not exist, skipping",
            "schema \"nosch\" does not exist, skipping",
        ]
    );
    notices(
        &mut s,
        "CREATE CONVERSION cs2.c1 FOR 'LATIN1' TO 'UTF8' FROM iso8859_1_to_utf8",
    );
    assert_eq!(
        notices(&mut s, "DROP SCHEMA cs2 CASCADE"),
        ["drop cascades to conversion cs2.c1"]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn the_built_in_conversions_and_their_functions_are_listed() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in [
        (
            "SELECT count(*), min(oid), max(oid), count(*) FILTER (WHERE condefault) \
             FROM pg_conversion WHERE oid < 16384",
            "128|4402|4531|128",
        ),
        (
            "SELECT description FROM pg_description WHERE objoid = 4404 AND classoid = 2607",
            "conversion for ISO-8859-5 to MULE_INTERNAL",
        ),
        (
            "SELECT proname || ':' || prolang || ':' || proargtypes::text || ':' || \
             prorettype || ':' || probin FROM pg_proc WHERE oid = 4375",
            "utf8_to_iso8859_1:13:23 23 2275 2281 23 16:23:$libdir/utf8_and_iso8859_1",
        ),
        (
            "SELECT count(DISTINCT p.oid) FROM pg_conversion c JOIN pg_proc p ON p.oid = c.conproc",
            "84",
        ),
        (
            "SELECT 'utf8_to_iso8859_1'::regproc::oid, 4375::regprocedure, \
             to_regproc('iso8859_1_to_utf8')::oid",
            "4375|utf8_to_iso8859_1(integer,integer,cstring,internal,integer,boolean)|4374",
        ),
        (
            "SELECT 'iso8859_1_to_utf8(int,int,cstring,internal,int,bool)'::regprocedure::oid, \
             'cstring'::regtype::oid, 2281::regtype",
            "4374|2275|internal",
        ),
        (
            "SELECT pg_conversion_is_visible(4402), pg_conversion_is_visible(1)",
            "t|NULL",
        ),
        (
            "SELECT pg_char_to_encoding('Latin-1'), pg_char_to_encoding('win932'), \
             pg_encoding_to_char(41), pg_char_to_encoding('l1')",
            "8|35|SHIFT_JIS_2004|-1",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    // a built-in object's own description gives way to a comment, removing
    // that leaves none, and an empty comment is none
    let read = "SELECT obj_description(4519, 'pg_conversion')";
    assert_eq!(one(&mut s, read), "conversion for UTF8 to LATIN1");
    ok(&mut s, "COMMENT ON CONVERSION utf8_to_iso_8859_1 IS 'mine'");
    assert_eq!(one(&mut s, read), "mine");
    ok(&mut s, "COMMENT ON CONVERSION utf8_to_iso_8859_1 IS NULL");
    assert_eq!(one(&mut s, read), "NULL");
    ok(&mut s, "COMMENT ON SCHEMA public IS NULL");
    assert_eq!(
        one(&mut s, "SELECT obj_description(2200, 'pg_namespace')"),
        "NULL"
    );
    ok(&mut s, "COMMENT ON SCHEMA public IS 'again'");
    assert_eq!(
        one(&mut s, "SELECT obj_description(2200, 'pg_namespace')"),
        "again"
    );
    for sql in [
        "CREATE TABLE tc (a int)",
        "COMMENT ON TABLE tc IS 'x'",
        "COMMENT ON TABLE tc IS ''",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT obj_description('tc'::regclass) IS NULL, \
             (SELECT count(*) FROM pg_description WHERE objoid = 'tc'::regclass)"
        ),
        "t|0"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
