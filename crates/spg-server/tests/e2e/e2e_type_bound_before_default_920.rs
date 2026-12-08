//! 9.2.0 — CREATE TABLE binds every column's type and collation before it
//! reads any default, so a type or collation that is not there is what
//! PostgreSQL 18.6 reports, wherever the column with a bad default stands.
//! SPG reported the default first. A column whose type has a precision
//! above 6 warns before its collation is looked up. Every expected answer
//! is PostgreSQL 18.6's to the same statement, measured over the wire.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{PgMessage, field, query};
use crate::e2e_table_locks_920::unique_dir;
use crate::e2e_timestamp_column_precision_920::extended;

/// Each notice and error, with its position when it has one.
fn answered(messages: &[PgMessage]) -> Vec<String> {
    let f = |m: &PgMessage, code| field(&m.body, code).unwrap_or_default();
    messages
        .iter()
        .filter(|m| matches!(m.ty, b'N' | b'E'))
        .map(|m| match field(&m.body, b'P') {
            Some(p) => format!("{} {} @{p}", f(m, b'C'), f(m, b'M')),
            None => format!("{} {}", f(m, b'C'), f(m, b'M')),
        })
        .collect()
}

fn cases() -> Vec<(&'static str, Vec<&'static str>)> {
    let missing = "42704 type \"nonexistent_e\" does not exist";
    let nocoll = "42704 collation \"nocoll\" for encoding \"UTF8\" does not exist";
    vec![
        (
            "CREATE TABLE e1 (a int DEFAULT 'x', b nonexistent_e)",
            vec![missing, "@39"],
        ),
        (
            "CREATE TABLE e2 (b nonexistent_e, a int DEFAULT 'x')",
            vec![missing, "@20"],
        ),
        (
            "CREATE TABLE e3 (a int DEFAULT 'x', b int CHECK (nocol > 0))",
            vec!["22P02 invalid input syntax for type integer: \"x\"", "@32"],
        ),
        (
            "CREATE TABLE e5 (a int DEFAULT nocol, b nonexistent_e)",
            vec![missing, "@41"],
        ),
        (
            "CREATE TABLE e7 (a int DEFAULT 'x', b int COLLATE nocoll)",
            vec![nocoll, "@43"],
        ),
        (
            "CREATE TABLE e8 (a int DEFAULT 'x', b text COLLATE nocoll)",
            vec![nocoll, "@44"],
        ),
        (
            "CREATE TABLE e9 (a nonexistent_e, a int)",
            vec![missing, "@20"],
        ),
        (
            "CREATE TABLE e10 (a int DEFAULT 'x', b int COLLATE \"C\")",
            vec!["42804 collations are not supported by type integer", "@44"],
        ),
        (
            "CREATE TEMP TABLE e12 (a int DEFAULT 'x', b nonexistent_e)",
            vec![missing, "@45"],
        ),
    ]
}

/// The error and its position, as one line.
fn error(parts: &[&str]) -> Vec<String> {
    vec![format!("{} {}", parts[0], parts[1])]
}

#[test]
fn a_missing_type_or_collation_is_reported_before_a_bad_default() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    for (sql, expected) in cases() {
        assert_eq!(answered(&query(&mut s, sql)), error(&expected), "{sql}");
    }
    // the columns before the collation warn, and so does its own type
    let precise =
        "CREATE TABLE e11 (a time(7) DEFAULT 'x', b time(8) COLLATE nocoll, c interval(9))";
    assert_eq!(
        answered(&query(&mut s, precise)),
        [
            "22023 TIME(7) precision reduced to maximum allowed, 6 @21",
            "22023 TIME(8) precision reduced to maximum allowed, 6 @44",
            "42704 collation \"nocoll\" for encoding \"UTF8\" does not exist @52",
        ]
    );
}

/// Over the extended protocol the same error comes from Execute; PostgreSQL's
/// position there is the one above, which Execute does not send yet.
#[test]
fn execute_reports_the_missing_type_first() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    for (sql, expected) in cases() {
        let (parsed, executed) = extended(&mut s, sql);
        assert_eq!(parsed, Vec::<String>::new(), "{sql}");
        assert_eq!(executed, [format!("ERROR {}", expected[0])], "{sql}");
    }
}
