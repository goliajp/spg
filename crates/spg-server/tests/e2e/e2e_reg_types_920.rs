//! 9.2.0 — every reg* type is an oid that renders as a name.
//!
//! Only `regclass`, `regtype` and `regproc` were. The others answered a
//! name as text, so `::oid` on them was `invalid input syntax for type
//! oid`, `pg_typeof` said `text` (or `regclass` for a built-in schema),
//! a user schema could not be named at all, an operator symbol was always
//! ambiguous, and `to_regnamespace` / `to_regrole` / `to_regoper` /
//! `to_regoperator` answered NULL. Expected values are PostgreSQL 18.6's
//! for the same statements.

use crate::e2e_drop_column_920::{across_restarts, err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn names_and_oids_resolve_both_ways() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s1",
        "CREATE TABLE s1.t (a int)",
        "CREATE FUNCTION s1.f(int, text) RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "CREATE ROLE rr",
        "COMMENT ON SCHEMA s1 IS 'c-s1'",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        for (sql, want) in [
            (
                "SELECT 's1'::regnamespace::text, 's1'::regnamespace::oid > 0, pg_typeof('s1'::regnamespace)",
                "s1|t|regnamespace",
            ),
            ("SELECT 'pg_catalog'::regnamespace::oid", "11"),
            (
                "SELECT 'rr'::regrole::text, pg_typeof('rr'::regrole)",
                "rr|regrole",
            ),
            (
                "SELECT 's1.f(int, text)'::regprocedure::text",
                "s1.f(integer,text)",
            ),
            (
                "SELECT 'now'::regproc::text, 'now'::regproc::oid",
                "now|1299",
            ),
            (
                "SELECT 'upper(text)'::regprocedure, 'abs(int4)'::regprocedure::oid",
                "upper(text)|1397",
            ),
            (
                "SELECT '+(int4,int4)'::regoperator::text, '+(integer,integer)'::regoperator::oid",
                "+(integer,integer)|551",
            ),
            (
                "SELECT 'simple'::regconfig, 'simple'::regconfig::oid",
                "simple|3748",
            ),
            (
                "SELECT 'simple'::regdictionary, 'simple'::regdictionary::oid",
                "simple|3765",
            ),
            (
                "SELECT '\"C\"'::regcollation, '\"C\"'::regcollation::oid, 'default'::regcollation::oid",
                "\"C\"|950|100",
            ),
            (
                "SELECT 16::regtype, 2200::regnamespace, 1259::regclass, 0::regclass, 0::regtype, \
                 '-'::regproc::oid, '-'::regclass",
                "boolean|public|pg_class|-|-|0|-",
            ),
            (
                "SELECT 1397::regprocedure, 871::regprocedure, 551::regoperator, 551::regoper, \
                 950::regcollation, 3765::regdictionary, 13184::regconfig",
                "abs(integer)|upper(text)|+(integer,integer)|pg_catalog.+|\"C\"|simple|english",
            ),
            (
                "SELECT '-'::regprocedure::oid, 0::regoper, 0::regrole, 0::regnamespace, \
                 '999999'::regnamespace, '-'::regtype",
                "0|0|-|-|999999|-",
            ),
            (
                "SELECT 'upper(text)'::regprocedure = 871, 'public'::regnamespace = 2200::oid",
                "t|t",
            ),
            (
                "SELECT to_regnamespace('s1')::text, to_regrole('rr')::text, to_regproc('now'), \
                 to_regprocedure('upper(text)'), to_regoperator('+(int4,int4)'), to_regcollation('\"C\"')",
                "s1|rr|now|upper(text)|+(integer,integer)|\"C\"",
            ),
            (
                "SELECT to_regprocedure('nosuch(int)'), to_regrole('nosuch'), \
                 to_regnamespace('nosuch'), to_regoper('nosuch'), to_regoperator('+(text,text)')",
                "NULL|NULL|NULL|NULL|NULL",
            ),
            (
                "SELECT obj_description('s1'::regnamespace, 'pg_namespace'), obj_description('s1'::regnamespace)",
                "c-s1|c-s1",
            ),
        ] {
            assert_eq!(one(s, sql), want, "{sql}");
        }
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_name_that_resolves_to_nothing_is_refused_as_postgresql_refuses_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in [
        (
            "SELECT 'nosuch'::regnamespace",
            "3F000 schema \"nosuch\" does not exist",
        ),
        (
            "SELECT 'nosuch'::regrole",
            "42704 role \"nosuch\" does not exist",
        ),
        (
            "SELECT 'upper'::regproc",
            "42725 more than one function named \"upper\"",
        ),
        (
            "SELECT '+'::regoper",
            "42725 more than one operator named +",
        ),
        (
            "SELECT 'nosuch(int)'::regprocedure",
            "42883 function \"nosuch(int)\" does not exist",
        ),
        (
            "SELECT 'upper'::regprocedure",
            "22P02 expected a left parenthesis",
        ),
        (
            "SELECT '+(int4,nosuch)'::regoperator",
            "42704 type \"nosuch\" does not exist",
        ),
        (
            "SELECT 'nosuch'::regconfig",
            "42704 text search configuration \"nosuch\" does not exist",
        ),
        (
            "SELECT 'nosuch'::regcollation",
            "42704 collation \"nosuch\" for encoding \"UTF8\" does not exist",
        ),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn built_in_functions_list_their_argument_types() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(proargtypes::text, '|' ORDER BY oid) FROM pg_proc \
             WHERE oid IN (1397, 871, 1299)"
        ),
        "25||23"
    );
    // the text search configurations SPG performs, at PG's oids
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(oid::text || '=' || cfgname, ',' ORDER BY oid) FROM pg_ts_config"
        ),
        "3748=simple,13184=english,13190=french,13192=german,13220=spanish"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT 'french'::regconfig::oid || '|' || to_tsvector('french'::regconfig, 'les chiens')"
        ),
        "13190|'chien':2 'le':1"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn reg_values_describe_as_their_types_and_errors_point_at_the_literal() {
    let dir = unique_dir();
    let (mut child, addr) = crate::e2e_table_locks_920::spawn(&dir);
    let mut s = crate::e2e_array_type_oids_v7400::handshake(&addr);
    assert_eq!(
        crate::e2e_array_type_oids_v7400::column_type_oids(
            &mut s,
            "SELECT 'upper(text)'::regprocedure, 551::regoper, '+(int4,int4)'::regoperator, \
             'public'::regnamespace, 'simple'::regconfig, 'simple'::regdictionary, \
             '\"C\"'::regcollation, 1397::regproc"
        ),
        [2202, 2203, 2204, 4089, 3734, 3769, 4191, 24]
    );
    assert_eq!(
        crate::e2e_array_type_oids_v7400::column_type_oids(
            &mut s,
            "SELECT to_regclass('pg_class'), to_regproc('now'), to_regprocedure('upper(text)'), \
             to_regnamespace('public'), to_regrole('nosuch'), to_regcollation('\"C\"')"
        ),
        [2205, 24, 2202, 4089, 4096, 4191]
    );
    let mut s = crate::e2e_table_locks_920::connect(&addr);
    // an overloaded built-in is named so it comes back to this one
    assert_eq!(
        one(&mut s, "SELECT 1397::regproc, 1299::regproc"),
        "pg_catalog.abs|now"
    );
    let mut s = crate::e2e_error_position_900::open(&addr);
    for sql in [
        "SELECT 'upper'::regproc",
        "SELECT '+'::regoper",
        "SELECT 'upper'::regprocedure",
        "SELECT '+(int4,nosuch)'::regoperator",
        "SELECT 'nosuch'::regnamespace",
    ] {
        let (_, _, position) = crate::e2e_error_position_900::refused(&mut s, sql);
        assert_eq!(
            position,
            Some(crate::e2e_error_position_900::at(sql, "'")),
            "{sql}"
        );
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A scalar subquery answers a reg* value as the value itself: its name
/// and its type, as the same expression answers outside a subquery. It
/// answered `regclass` as the bare oid (`1259`, typed `integer`) and
/// refused `regrole`, `regnamespace` and `regprocedure` outright.
#[test]
fn a_subquery_answers_a_reg_value_as_itself() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE SCHEMA s1");
    ok(&mut s, "CREATE ROLE rr");
    for (ty, literal) in [
        ("regclass", "pg_class"),
        ("regproc", "now"),
        ("regprocedure", "lower(text)"),
        ("regtype", "int4"),
        ("regrole", "rr"),
        ("regnamespace", "s1"),
        ("regconfig", "english"),
    ] {
        let expr = format!("'{literal}'::{ty}");
        let direct = one(&mut s, &format!("SELECT {expr}, pg_typeof({expr})"));
        let sub = one(
            &mut s,
            &format!("SELECT (SELECT {expr}), pg_typeof((SELECT {expr}))"),
        );
        assert_eq!(sub, direct, "{ty}");
        assert!(direct.ends_with(&format!("|{ty}")), "{ty}: {direct}");
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT count(*) FROM pg_class WHERE oid IN (SELECT 'pg_class'::regclass)"
        ),
        "1"
    );
    // stored in a text column as the name it reads as, whichever road the
    // value takes there
    let row = "'pg_class'::regclass, 's1'::regnamespace, 'now'::regproc";
    for sql in [
        String::from("CREATE TABLE rv (c text, n text, p text)"),
        String::from("CREATE TABLE rs (c text, n text, p text)"),
        format!("INSERT INTO rv VALUES ({row})"),
        format!("INSERT INTO rs SELECT {row}"),
    ] {
        ok(&mut s, &sql);
    }
    assert_eq!(one(&mut s, "SELECT * FROM rv"), "pg_class|s1|now");
    assert_eq!(one(&mut s, "SELECT * FROM rs"), "pg_class|s1|now");
    child.kill().unwrap();
    child.wait().unwrap();
}

/// `pg_proc.proisstrict` is PostgreSQL's own: `array_append`, `concat`,
/// `format`, the aggregates and the window functions are not strict. SPG
/// answered true for every built-in function.
#[test]
fn built_in_functions_say_whether_they_are_strict() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(proname || ':' || proisstrict, ' ' ORDER BY oid) FROM pg_proc \
             WHERE oid IN (378, 1317, 870, 3058, 3059, 3539, 2108, 3100, 1344, 384, 395, 2058)"
        ),
        "array_append:false array_to_string:false array_to_string:true lower:true length:true \
         sqrt:true age:true sum:false concat:false concat_ws:false row_number:false format:false"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// An `EXECUTE` argument takes the type its `PREPARE` declared, without the
/// type's modifier. SPG ignored the declaration: `$1` stayed text.
#[test]
fn an_execute_argument_takes_the_declared_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "PREPARE p1(regclass) AS SELECT $1, pg_typeof($1)",
        "PREPARE p2(int) AS SELECT $1 + 1, pg_typeof($1)",
        "PREPARE p3(numeric(5,1)) AS SELECT $1",
        "PREPARE p4(int) AS SELECT $1",
        "PREPARE p5(varchar(3)) AS SELECT $1, length($1)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("EXECUTE p1('pg_class')", "pg_class|regclass"),
        ("EXECUTE p2('5')", "6|integer"),
        ("EXECUTE p3(2.25)", "2.25"),
        ("EXECUTE p5('abcdef')", "abcdef|6"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    assert_eq!(
        err(&mut s, "EXECUTE p4('x')"),
        "22P02 invalid input syntax for type integer: \"x\""
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A `::regrole` in a JOIN's WHERE is pushed down into one side's scan,
/// and resolved there: it reported the role as missing.
#[test]
fn a_role_named_in_a_joins_where_resolves() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE g",
        "CREATE ROLE m",
        "GRANT g TO m",
        "CREATE TABLE t1 (r regrole)",
        "INSERT INTO t1 VALUES ('g'), ('m')",
        "CREATE TABLE t2 (a int)",
        "INSERT INTO t2 VALUES (1)",
        "CREATE TABLE t3 (r regrole)",
        "INSERT INTO t3 VALUES ('g')",
    ] {
        ok(&mut s, sql);
    }
    for (sql, n) in [
        (
            "SELECT count(*) FROM t2 JOIN t1 ON true JOIN t3 ON true WHERE t3.r = 'g'::regrole",
            "2",
        ),
        ("SELECT count(*) FROM t2, t1 WHERE t1.r = 'g'::regrole", "1"),
        (
            "SELECT count(*) FROM t2 CROSS JOIN t1 CROSS JOIN t3 WHERE t1.r = 'm'::regrole",
            "1",
        ),
    ] {
        assert_eq!(one(&mut s, sql), n, "{sql}");
    }
    for sql in [
        "SELECT count(*) FROM pg_auth_members a JOIN pg_roles m ON m.oid = a.member WHERE a.roleid = 'g'::regrole",
        "SELECT count(*) FROM pg_auth_members a JOIN pg_roles m ON m.oid = a.member WHERE m.oid = 'm'::regrole",
        "SELECT count(*) FROM pg_roles m JOIN pg_auth_members a ON m.oid = a.member WHERE a.roleid = 'g'::regrole",
        "SELECT count(*) FROM t1 JOIN t2 ON true WHERE t1.r = 'g'::regrole",
        "SELECT count(*) FROM t2 JOIN t1 ON true WHERE t1.r = 'g'::regrole",
    ] {
        assert_eq!(one(&mut s, sql), "1", "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
