//! Statements PostgreSQL 18.6 analyses as they are written or declared,
//! where the SQLSTATE, message or position differed: a literal a column
//! cannot read, a sign on an untyped parameter, a sequence's type, a
//! policy's qualifiers, a column default, a type's length.

use crate::e2e_error_position_900::{field, query, run};
use crate::e2e_error_position_gaps_920::{Case, differences, server};

/// A column default whose operator fails is kept, and each INSERT that
/// computes it fails with the operator's error.
#[test]
fn an_insert_computes_a_failing_default() {
    let (_guard, mut s) = server();
    run(&mut s, "CREATE TABLE x1 (id int, a int DEFAULT 1/0)");
    let msgs = query(&mut s, "INSERT INTO x1 (id) VALUES (1)");
    let e = msgs.iter().find(|m| m.ty == b'E').expect("an error");
    assert_eq!(field(&e.body, b'C').as_deref(), Some("22012"));
    let msgs = query(&mut s, "INSERT INTO x1 VALUES (1, 5)");
    assert!(
        msgs.iter().all(|m| m.ty != b'E'),
        "an explicit value needs no default"
    );
}

/// A quoted literal a column cannot read is reported at that literal, not at
/// an earlier one with the same text, and not at all where a cast reads it.
#[test]
fn a_literal_is_reported_where_its_column_reads_it() {
    let cases: [Case<'_>; 10] = [
        (
            "UPDATE t SET a = 'abc', n = 'abc'",
            &[],
            &[],
            "22P02",
            "invalid input syntax for type integer: \"abc\"",
            Some(29),
        ),
        (
            "UPDATE t SET a = 'abc', n = 'abc' WHERE id = $1",
            &["1"],
            &[],
            "22P02",
            "invalid input syntax for type integer: \"abc\"",
            Some(29),
        ),
        (
            "UPDATE t SET n='abc' WHERE a = 'abc'",
            &[],
            &[],
            "22P02",
            "invalid input syntax for type integer: \"abc\"",
            Some(16),
        ),
        (
            "INSERT INTO t (id, a, n) VALUES (12, 'abc', 'abc')",
            &[],
            &[],
            "22P02",
            "invalid input syntax for type integer: \"abc\"",
            Some(45),
        ),
        (
            "INSERT INTO t (id, a, n) VALUES ($1, 'abc', 'abc')",
            &["12"],
            &[],
            "22P02",
            "invalid input syntax for type integer: \"abc\"",
            Some(45),
        ),
        (
            "INSERT INTO t (id, a, n) VALUES (11, 'abc', 'abc'::text::int)",
            &[],
            &[],
            "22P02",
            "invalid input syntax for type integer: \"abc\"",
            None,
        ),
        (
            "VALUES (1, 'abc', 'abc'::text::int)",
            &[],
            &[],
            "22P02",
            "invalid input syntax for type integer: \"abc\"",
            None,
        ),
        (
            "SELECT 'abc'::int, 'abc'::text::int",
            &[],
            &[],
            "22P02",
            "invalid input syntax for type integer: \"abc\"",
            Some(8),
        ),
        (
            "SELECT 'abc' FROM t WHERE n = 'abc'",
            &[],
            &[],
            "22P02",
            "invalid input syntax for type integer: \"abc\"",
            Some(31),
        ),
        (
            "DELETE FROM t WHERE a = 'abc' AND n = 'abc'",
            &[],
            &[],
            "22P02",
            "invalid input syntax for type integer: \"abc\"",
            Some(39),
        ),
    ];
    assert_eq!(differences(&cases), Vec::<String>::new());
}

/// A sign on a parameter with no declared type has no operator to choose,
/// before any value is fitted to its column.
#[test]
fn a_sign_on_an_untyped_parameter_is_ambiguous() {
    let cases: [Case<'_>; 4] = [
        (
            "INSERT INTO t (id, n) VALUES (-$1, 'abc')",
            &["5"],
            &[],
            "42725",
            "operator is not unique: - unknown",
            Some(31),
        ),
        (
            "INSERT INTO t (id, n) VALUES (-$1, 'abc')",
            &["5"],
            &[23],
            "22P02",
            "invalid input syntax for type integer: \"abc\"",
            Some(36),
        ),
        (
            "VALUES (-$1, nope)",
            &["5"],
            &[],
            "42725",
            "operator is not unique: - unknown",
            Some(9),
        ),
        (
            "SELECT * FROM t WHERE id = -$1",
            &["5"],
            &[23],
            "ok",
            "",
            None,
        ),
    ];
    assert_eq!(differences(&cases), Vec::<String>::new());
}

/// A sequence's AS type is looked up, then required to be an integer type.
#[test]
fn a_sequence_type_must_be_an_integer_type() {
    let cases: [Case<'_>; 3] = [
        (
            "CREATE SEQUENCE sq AS nosuchtype",
            &[],
            &[],
            "42704",
            "type \"nosuchtype\" does not exist",
            Some(23),
        ),
        (
            "CREATE SEQUENCE sq AS text",
            &[],
            &[],
            "22023",
            "sequence type must be smallint, integer, or bigint",
            None,
        ),
        ("CREATE SEQUENCE sq AS bigint", &[], &[], "ok", "", None),
    ];
    assert_eq!(differences(&cases), Vec::<String>::new());
}

/// A type that exists but is not an integer one, written in two words,
/// built in but not listed by the parser, or made by a user (a domain
/// over integer too), is refused as not an integer type.
#[test]
fn a_sequence_of_an_existing_type_is_refused_as_not_an_integer() {
    let not_int = "sequence type must be smallint, integer, or bigint";
    let at = |sql| -> Case<'_> { (sql, &[], &[], "22023", not_int, None) };
    let cases: [Case<'_>; 4] = [
        at("CREATE SEQUENCE sq AS double precision"),
        at("CREATE SEQUENCE sq AS character varying"),
        at("CREATE SEQUENCE sq AS bit varying"),
        at("CREATE SEQUENCE sq AS int4range"),
    ];
    assert_eq!(differences(&cases), Vec::<String>::new());
    let (_guard, mut s) = server();
    run(&mut s, "CREATE DOMAIN dmi AS int");
    let msgs = query(&mut s, "CREATE SEQUENCE sq AS dmi");
    let e = msgs.iter().find(|m| m.ty == b'E').expect("an error");
    assert_eq!(field(&e.body, b'C').as_deref(), Some("22023"));
    assert_eq!(field(&e.body, b'M').as_deref(), Some(not_int));
    assert_eq!(field(&e.body, b'P'), None);
}

/// A policy's USING and WITH CHECK are analysed when the policy is made.
#[test]
fn a_policy_qualifier_is_analysed_at_create() {
    let cases: [Case<'_>; 4] = [
        (
            "CREATE POLICY p ON t USING (n = 'abc')",
            &[],
            &[],
            "22P02",
            "invalid input syntax for type integer: \"abc\"",
            None,
        ),
        (
            "CREATE POLICY p ON t FOR INSERT WITH CHECK (a + 1 > 0)",
            &[],
            &[],
            "42883",
            "operator does not exist: text + integer",
            None,
        ),
        (
            "CREATE POLICY p ON t USING (n)",
            &[],
            &[],
            "42804",
            "argument of POLICY must be type boolean, not type integer",
            None,
        ),
        (
            "CREATE POLICY p ON t USING (a = current_user AND n > 0)",
            &[],
            &[],
            "ok",
            "",
            None,
        ),
    ];
    assert_eq!(differences(&cases), Vec::<String>::new());
}

/// An operator failing in a column default fails each INSERT using it, not
/// the CREATE TABLE; a literal its column cannot read fails at once.
#[test]
fn a_failing_operator_in_a_default_is_left_to_insert() {
    let cases: [Case<'_>; 3] = [
        (
            "CREATE TABLE x1 (a int DEFAULT 1/0)",
            &[],
            &[],
            "ok",
            "",
            None,
        ),
        (
            "CREATE TABLE x1 (a int DEFAULT -(-2147483648))",
            &[],
            &[],
            "ok",
            "",
            None,
        ),
        (
            "CREATE TABLE x1 (a int DEFAULT 1/0, b int DEFAULT 'abc')",
            &[],
            &[],
            "22P02",
            "invalid input syntax for type integer: \"abc\"",
            Some(51),
        ),
    ];
    assert_eq!(differences(&cases), Vec::<String>::new());
}

/// CREATE TABLE leaves to each INSERT a default that fails in a cast, in
/// the column's type, length or precision, while a literal the column's
/// type cannot read is refused at once; ADD COLUMN computes a constant
/// default once even on an empty table, a volatile one only per row.
#[test]
fn a_default_fails_where_postgresql_computes_it() {
    let ok = |sql| -> Case<'_> { (sql, &[], &[], "ok", "", None) };
    let cases: [Case<'_>; 8] = [
        ok("CREATE TABLE x3 (a int DEFAULT (1/0)::int)"),
        ok("CREATE TABLE x3 (a smallint DEFAULT 100000)"),
        ok("CREATE TABLE x3 (a int DEFAULT 3000000000)"),
        ok("CREATE TABLE x3 (a numeric(2) DEFAULT 1000)"),
        ok("CREATE TABLE x3 (a varchar(2) DEFAULT 'abcdef')"),
        ok("CREATE TABLE x3 (a char(2) DEFAULT 'abcdef')"),
        (
            "CREATE TABLE x3 (a int DEFAULT '99999999999')",
            &[],
            &[],
            "22003",
            "value \"99999999999\" is out of range for type integer",
            Some(32),
        ),
        (
            "CREATE TABLE x3 (a date DEFAULT '2020-13-01')",
            &[],
            &[],
            "22008",
            "date/time field value out of range: \"2020-13-01\"",
            Some(33),
        ),
    ];
    assert_eq!(differences(&cases), Vec::<String>::new());
    let (_guard, mut s) = server();
    run(
        &mut s,
        "CREATE TABLE x3 (id int, a smallint DEFAULT 100000, b varchar(2) DEFAULT 'abcdef')",
    );
    run(&mut s, "CREATE TABLE te (id int)");
    let code = |s: &mut std::net::TcpStream, sql: &str| {
        let msgs = query(s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E');
        e.and_then(|e| field(&e.body, b'C'))
    };
    for (sql, want) in [
        ("INSERT INTO x3 (id, b) VALUES (1, 'q')", Some("22003")),
        ("INSERT INTO x3 (id, a) VALUES (1, 1)", Some("22001")),
        ("ALTER TABLE te ADD COLUMN z int DEFAULT 1/0", Some("22012")),
        (
            "ALTER TABLE te ADD COLUMN z varchar(2) DEFAULT 'abcdef'",
            Some("22001"),
        ),
        (
            "ALTER TABLE te ADD COLUMN z smallint DEFAULT 100000",
            Some("22003"),
        ),
        (
            "ALTER TABLE te ADD COLUMN z int DEFAULT random()::int / 0",
            None,
        ),
    ] {
        assert_eq!(code(&mut s, sql).as_deref(), want, "{sql}");
    }
}

/// A string or bit type of length 0 is refused at its name.
#[test]
fn a_zero_length_string_or_bit_type_is_refused() {
    let cases: [Case<'_>; 5] = [
        (
            "CREATE TABLE x1 (a varchar(0))",
            &[],
            &[],
            "22023",
            "length for type varchar must be at least 1",
            Some(20),
        ),
        (
            "CREATE TABLE x1 (a character varying(0))",
            &[],
            &[],
            "22023",
            "length for type varchar must be at least 1",
            Some(20),
        ),
        (
            "CREATE TABLE x1 (a bit(0))",
            &[],
            &[],
            "22023",
            "length for type bit must be at least 1",
            Some(20),
        ),
        (
            "SELECT 'a'::varchar(0)",
            &[],
            &[],
            "22023",
            "length for type varchar must be at least 1",
            Some(13),
        ),
        (
            "ALTER TABLE t ADD COLUMN z char(0)",
            &[],
            &[],
            "22023",
            "length for type char must be at least 1",
            Some(28),
        ),
    ];
    assert_eq!(differences(&cases), Vec::<String>::new());
}

/// A cast to a string or bit type of length 0 is refused at the type's
/// name, a qualified one at its schema, `bit varying` as varbit.
#[test]
fn a_zero_length_cast_is_refused_at_its_type() {
    let at = |sql, shown, pos| -> Case<'_> { (sql, &[], &[], "22023", shown, Some(pos)) };
    let varchar = "length for type varchar must be at least 1";
    let varbit = "length for type varbit must be at least 1";
    let char0 = "length for type char must be at least 1";
    let cases: [Case<'_>; 7] = [
        at("SELECT  'a' :: pg_catalog.varchar(0)", varchar, 16),
        at("SELECT CAST('a' AS varchar(0))", varchar, 20),
        at("SELECT B'1'::bit varying(0)", varbit, 14),
        at("SELECT CAST(B'1' AS bit varying(0))", varbit, 21),
        at("SELECT 'a'::varchar(1), 'b'::char(0)", char0, 30),
        at("CREATE VIEW v0 AS SELECT 'a'::varchar(0) AS c", varchar, 31),
        at("CREATE TABLE x2 (a bit varying(0))", varbit, 20),
    ];
    assert_eq!(differences(&cases), Vec::<String>::new());
}
