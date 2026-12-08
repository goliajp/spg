//! Statements PostgreSQL 18.6 analyses as they are written or declared,
//! where the SQLSTATE, message or position differed: a literal a column
//! cannot read, a sign on an untyped parameter, a sequence's type, a
//! policy's qualifiers, a column default, a type's length.

use crate::e2e_error_position_gaps_920::{Case, differences, server};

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

