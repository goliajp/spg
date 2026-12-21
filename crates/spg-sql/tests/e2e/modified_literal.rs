//! `time(3) '…'`: a type written with its modifier before a string is the string cast to it,
//! under the PostgreSQL dialect only.

use spg_sql::lexer::Dialect;
use spg_sql::parser::{parse_statement, parse_statement_noting};

const MYSQL: Dialect = Dialect {
    backslash_escapes: true,
    double_quoted_identifiers: false,
    speaks_mysql: true,
    older_release: false,
};

#[test]
fn a_modified_type_before_a_string_is_its_cast() {
    for (literal, ty) in [
        ("time(3) 'v'", "time(3)"),
        ("TIME (0) 'v'", "time(0)"),
        ("time(3) with time zone 'v'", "time(3) with time zone"),
        ("time(3) without time zone 'v'", "time(3)"),
        ("timetz(3) 'v'", "timetz(3)"),
        ("timestamp(3) 'v'", "timestamp(3)"),
        (
            "timestamp(0) with time zone 'v'",
            "timestamp(0) with time zone",
        ),
        ("timestamptz(3) 'v'", "timestamptz(3)"),
        ("interval(3) 'v'", "interval(3)"),
        ("varchar(2) 'v'", "varchar(2)"),
        ("character varying(2) 'v'", "varchar(2)"),
        ("char(3) 'v'", "char(3)"),
        ("numeric(4,1) 'v'", "numeric(4,1)"),
        ("numeric(4,-1) 'v'", "numeric(4,-1)"),
        ("bit(3) 'v'", "bit(3)"),
        ("bit varying(3) 'v'", "bit varying(3)"),
        ("pg_catalog.varchar(2) 'v'", "pg_catalog.varchar(2)"),
        ("pg_catalog.interval(6) 'v'", "pg_catalog.interval(6)"),
    ] {
        assert_eq!(
            parse_statement(&format!("SELECT {literal}, 1")).expect(literal),
            parse_statement(&format!("SELECT CAST('v' AS {ty}), 1")).expect(ty),
            "{literal}"
        );
    }
}

#[test]
fn a_precision_over_six_is_warned_of_once() {
    for (literal, warning) in [
        ("time(7) 'v'", "TIME(7)"),
        ("time(7) with time zone 'v'", "TIME(7) WITH TIME ZONE"),
        ("timestamp(8) 'v'", "TIMESTAMP(8)"),
        ("interval(7) 'v'", "INTERVAL(7)"),
    ] {
        let (_, notices) =
            parse_statement_noting(&format!("SELECT {literal}"), Dialect::PG).expect(literal);
        assert_eq!(
            notices,
            [format!("{warning} precision reduced to maximum allowed, 6")]
        );
    }
}

/// The token a refused statement's error points at.
fn refused_at(sql: &str) -> usize {
    parse_statement(sql).expect_err(sql).token_pos
}

#[test]
fn a_modifier_that_is_not_one_number_is_refused_at_it() {
    assert_eq!(refused_at("SELECT time(-1) '12:00'"), 3);
    assert_eq!(refused_at("SELECT time(1.5) '12:00'"), 3);
    assert_eq!(refused_at("SELECT interval(-1) '1 s'"), 3);
    assert_eq!(refused_at("SELECT varchar(1,2) 'abc'"), 4);
    assert_eq!(refused_at("SELECT nosuch(3) 5"), 5);
    // a length of 0, at the type's name
    assert_eq!(refused_at("SELECT 1, varchar(0) 'a'"), 3);
    assert_eq!(refused_at("SELECT bit varying(0) '1'"), 1);
    assert_eq!(refused_at("SELECT pg_catalog.bpchar(0) 'a'"), 1);
}

#[test]
fn a_list_that_is_no_modifier_is_refused_where_a_call_would_be() {
    for (sql, at) in [
        ("SELECT numeric(4 1) '12.34'", 4),
        ("SELECT numeric(4,) '12.34'", 5),
        ("SELECT bpchar() 'a'", 4),
        ("SELECT now() 'x'", 4),
    ] {
        assert_eq!(refused_at(sql), at, "{sql}");
    }
}

#[test]
fn a_modifier_the_type_does_not_take_is_refused_at_its_name() {
    let zone = " WITH TIME ZONE precision must not be negative";
    for (literal, message) in [
        ("numeric(4,1,7) '12.34'", "invalid NUMERIC type modifier"),
        ("decimal(1,2,3) '1'", "invalid NUMERIC type modifier"),
        ("timetz(-1) '12:34:56.5+00'", &format!("TIME(-1){zone}")),
        (
            "timestamptz(-1) '2020-01-01'",
            &format!("TIMESTAMP(-1){zone}"),
        ),
        (
            "pg_catalog.time(-1) '12:00'",
            "TIME(-1) precision must not be negative",
        ),
        ("timetz(1,2) '12:00+00'", "invalid type modifier"),
        (
            "pg_catalog.timestamp(1,2) '2020-01-01'",
            "invalid type modifier",
        ),
        ("bit(-1) '1'", "length for type bit must be at least 1"),
        ("bit(1,2) '1'", "invalid type modifier"),
        (
            "bit varying(-1) '1'",
            "length for type varbit must be at least 1",
        ),
        ("bpchar(-1) 'a'", "length for type char must be at least 1"),
        ("pg_catalog.varchar(1,2) 'a'", "invalid type modifier"),
        (
            "\"pg_catalog\".numeric(4,1,7) '12.34'",
            "invalid NUMERIC type modifier",
        ),
        (
            "\"pg_catalog\".timetz(-1) '12:34:56.5+00'",
            &format!("TIME(-1){zone}"),
        ),
        (
            "\"pg_catalog\".varchar(0) 'a'",
            "length for type varchar must be at least 1",
        ),
        ("\"pg_catalog\".bpchar(1,2) 'a'", "invalid type modifier"),
        (
            "pg_catalog.\"numeric\"(4,1,7) '12.34'",
            "invalid NUMERIC type modifier",
        ),
        (
            "\"pg_catalog\".\"numeric\"(4,1,7) '12.34'",
            "invalid NUMERIC type modifier",
        ),
        (
            "pg_catalog.\"timetz\"(-1) '12:34:56.5+00'",
            &format!("TIME(-1){zone}"),
        ),
        ("pg_catalog.\"bit\"(1,2) '1'", "invalid type modifier"),
    ] {
        let sql = format!("SELECT {literal}");
        let e = parse_statement(&sql).expect_err(&sql);
        assert_eq!((e.token_pos, e.message.as_str()), (1, message), "{sql}");
    }
}

#[test]
fn an_expression_keyword_is_no_type_name() {
    for (call, string_at) in [
        ("coalesce(1, 2)", 7),
        ("COALESCE(1, 2)", 7),
        ("row(1, 2)", 7),
        ("nullif(1, 2)", 7),
        ("greatest(1, 2)", 7),
        ("least(1, 2)", 7),
        ("substring(1,2)", 7),
        ("xmlconcat(1)", 5),
    ] {
        let sql = format!("SELECT {call} 'x'");
        let e = parse_statement(&sql).expect_err(&sql);
        assert_eq!(
            (e.token_pos, e.message.as_str()),
            (string_at, "syntax error at or near \"'x'\""),
            "{sql}"
        );
    }
}

#[test]
fn without_a_string_the_words_keep_their_reading() {
    for (sql, same) in [
        ("SELECT time(3)", "SELECT \"time\"(3)"),
        ("SELECT f(3) AS g", "SELECT \"f\"(3) AS g"),
        ("SELECT s.f(3), 'x'", "SELECT s.\"f\"(3), 'x'"),
        ("SELECT varchar(2) || 'x'", "SELECT \"varchar\"(2) || 'x'"),
        ("SELECT time '12:00'", "SELECT CAST('12:00' AS time)"),
        (
            "SELECT timestamp with time zone 'v', time without time zone 'v'",
            "SELECT CAST('v' AS timestamptz), CAST('v' AS time)",
        ),
    ] {
        assert_eq!(
            parse_statement(sql).expect(sql).to_string(),
            parse_statement(same).expect(same).to_string(),
            "{sql}"
        );
    }
    for sql in [
        "SELECT interval '1' day",
        "SELECT interval '1.5' second(1)",
        "SELECT time FROM t",
    ] {
        parse_statement(sql).expect(sql);
    }
}

#[test]
fn mysql_reads_no_modified_literal() {
    for sql in [
        "SELECT time(3) '12:00'",
        "SELECT timestamp(3) '2020-01-01'",
        "SELECT char(65) 'x'",
        "SELECT interval(3) '1 s'",
        "SELECT varchar(2) 'abc'",
    ] {
        let read = parse_statement_noting(sql, MYSQL);
        assert!(
            read.as_ref()
                .map_or(true, |(s, _)| !s.to_string().contains("CAST")
                    && !s.to_string().contains("::")),
            "{sql}: {read:?}"
        );
    }
}
