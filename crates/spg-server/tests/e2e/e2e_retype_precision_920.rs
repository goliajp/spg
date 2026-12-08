//! 9.2.0 — `ALTER COLUMN … TYPE` to a time, timestamp or interval type with a precision above 6.
//!
//! PostgreSQL 18.6 keeps precision 6 and warns 22023 twice per retyped column: placed at the type
//! name as the type is bound, and again, unplaced, as the new row is described, every bound
//! warning of the statement before the first described one. It binds the type only once the table
//! and the column are found, so a missing one is refused without a warning. SPG kept precision 6
//! and said nothing. Every expected answer is PostgreSQL 18.6's, measured over the wire.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{query, read_until_ready, send_msg};
use crate::e2e_table_locks_920::{ok, unique_dir};
use crate::e2e_timestamp_column_precision_920::{answered, bound, described, error, extended};

const SUFFIX: &str = "precision reduced to maximum allowed, 6";

fn warned_twice(kind: &str, at: usize) -> Vec<String> {
    let message = format!("{kind} {SUFFIX}");
    vec![
        bound(&message, at),
        described(&message),
        "COMPLETE ALTER TABLE".into(),
    ]
}

#[test]
fn a_retyped_column_warns_as_postgres_does() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(
        &mut s,
        "CREATE TABLE at1 (a time, b timetz, c interval, d timestamp, e timestamptz)",
    );
    for (sql, kind, at) in [
        ("ALTER TABLE at1 ALTER COLUMN a TYPE time(7)", "TIME(7)", 37),
        (
            "ALTER TABLE at1 ALTER COLUMN b TYPE timetz(7)",
            "TIME(7) WITH TIME ZONE",
            37,
        ),
        (
            "ALTER TABLE at1 ALTER COLUMN c TYPE interval(7)",
            "INTERVAL(7)",
            37,
        ),
        (
            "ALTER TABLE at1 ALTER COLUMN d TYPE timestamp(7)",
            "TIMESTAMP(7)",
            37,
        ),
        (
            "ALTER TABLE at1 ALTER COLUMN e TYPE timestamptz(7)",
            "TIMESTAMP(7) WITH TIME ZONE",
            37,
        ),
        (
            "ALTER TABLE at1 ALTER a TYPE pg_catalog.time(7)",
            "TIME(7)",
            30,
        ),
        (
            "ALTER TABLE at1 ALTER COLUMN a TYPE time(7) USING a::time",
            "TIME(7)",
            37,
        ),
    ] {
        assert_eq!(
            answered(&query(&mut s, sql)),
            warned_twice(kind, at),
            "{sql}"
        );
    }
    let sql =
        "ALTER TABLE at1 ALTER COLUMN a SET DATA TYPE time(9), ALTER COLUMN c TYPE interval(8)";
    let (time9, interval8) = (format!("TIME(9) {SUFFIX}"), format!("INTERVAL(8) {SUFFIX}"));
    assert_eq!(
        answered(&query(&mut s, sql)),
        [
            bound(&time9, 46),
            bound(&interval8, 75),
            described(&time9),
            described(&interval8),
            "COMPLETE ALTER TABLE".into(),
        ],
        "{sql}"
    );
    for (sql, refusal) in [
        (
            "ALTER TABLE nosuch ALTER COLUMN a TYPE time(7)",
            "42P01 relation \"nosuch\" does not exist",
        ),
        (
            "ALTER TABLE at1 ALTER COLUMN nosuch TYPE time(7)",
            "42703 column \"nosuch\" of relation \"at1\" does not exist",
        ),
    ] {
        assert_eq!(answered(&query(&mut s, sql)), [error(refusal)], "{sql}");
    }
    // a session that hides warnings gets none
    ok(&mut s, "SET client_min_messages = error");
    let sql = "ALTER TABLE at1 ALTER COLUMN a TYPE time(8)";
    assert_eq!(
        answered(&query(&mut s, sql)),
        ["COMPLETE ALTER TABLE"],
        "{sql}"
    );
    ok(&mut s, "RESET client_min_messages");
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(format_type(atttypid, atttypmod), ',' ORDER BY attnum) \
             FROM pg_attribute WHERE attrelid = 'at1'::regclass AND attnum > 0"
        ),
        "time(6) without time zone,time(6) with time zone,interval(6),\
         timestamp(6) without time zone,timestamp(6) with time zone"
    );
}

#[test]
fn each_retyped_column_warns_until_the_first_refusal() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "CREATE TABLE p5 (a time, b time)");
    let time = |n: u8| format!("TIME({n}) {SUFFIX}");
    let no_zz = error("42703 column \"zz\" of relation \"p5\" does not exist");
    let no_nope = error("42P01 relation \"nope\" does not exist");
    for (sql, want) in [
        // a column bound before the missing one warns at its type, and nothing is described
        (
            "ALTER TABLE p5 ALTER COLUMN a TYPE time(7), ALTER COLUMN zz TYPE time(8)",
            vec![bound(&time(7), 36), no_zz.clone()],
        ),
        (
            "ALTER TABLE p5 ALTER COLUMN zz TYPE time(8), ALTER COLUMN a TYPE time(7)",
            vec![no_zz.clone()],
        ),
        (
            "ALTER TABLE p5 ALTER COLUMN a TYPE time(7), ADD COLUMN c int, \
             ALTER COLUMN zz TYPE time(8)",
            vec![bound(&time(7), 36), no_zz.clone()],
        ),
        (
            "ALTER TABLE p5 ALTER COLUMN a TYPE time(7), ALTER COLUMN zz TYPE int",
            vec![bound(&time(7), 36), no_zz.clone()],
        ),
        // the statements of one query each warn as they run, a later refusal withdraws none
        (
            "ALTER TABLE p5 ALTER COLUMN a TYPE time(9); \
             ALTER TABLE nope ALTER COLUMN b TYPE time(8)",
            vec![
                bound(&time(9), 36),
                described(&time(9)),
                "COMPLETE ALTER TABLE".into(),
                no_nope.clone(),
            ],
        ),
        (
            "ALTER TABLE p5 ALTER COLUMN a TYPE time(7); \
             ALTER TABLE p5 ALTER COLUMN b TYPE time(8)",
            vec![
                bound(&time(7), 36),
                described(&time(7)),
                "COMPLETE ALTER TABLE".into(),
                bound(&time(8), 80),
                described(&time(8)),
                "COMPLETE ALTER TABLE".into(),
            ],
        ),
    ] {
        assert_eq!(answered(&query(&mut s, sql)), want, "{sql}");
    }
    // over Parse, Bind and Execute the warnings come with the execution, not the parse
    let sql = "ALTER TABLE p5 ALTER COLUMN a TYPE time(7), ALTER COLUMN zz TYPE time(8)";
    assert_eq!(
        extended(&mut s, sql),
        (vec![], vec![bound(&time(7), 36), no_zz.clone()]),
        "{sql}"
    );
    let sql = "ALTER TABLE nope ALTER COLUMN b TYPE time(8)";
    assert_eq!(extended(&mut s, sql), (vec![], vec![no_nope]), "{sql}");
    let sql = "ALTER TABLE p5 ALTER COLUMN a TYPE time(7)";
    assert_eq!(
        extended(&mut s, sql),
        (
            vec![],
            vec![
                bound(&time(7), 36),
                described(&time(7)),
                "COMPLETE ALTER TABLE".into()
            ]
        ),
        "{sql}"
    );
}

/// What each Execute of the statement `sql` answers, Parse once as `r` and a simple query sent
/// between.
fn executed_twice(s: &mut std::net::TcpStream, sql: &str) -> Vec<Vec<String>> {
    send_msg(s, b'P', format!("r\0{sql}\0\0\0").as_bytes());
    send_msg(s, b'S', &[]);
    assert_eq!(
        answered(&read_until_ready(s)),
        Vec::<String>::new(),
        "{sql}"
    );
    assert_eq!(answered(&query(s, "SELECT 1")), ["COMPLETE SELECT 1"]);
    let mut answers = Vec::new();
    for _ in 0..2 {
        send_msg(s, b'B', b"\0r\0\0\0\0\0\0\0");
        send_msg(s, b'E', b"\0\0\0\0\0");
        send_msg(s, b'S', &[]);
        answers.push(answered(&read_until_ready(s)));
    }
    send_msg(s, b'C', b"Sr\0");
    send_msg(s, b'S', &[]);
    read_until_ready(s);
    answers
}

#[test]
fn a_prepared_retype_warns_at_each_execution() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "CREATE TABLE p6 (a time, b time)");
    let sql = "ALTER TABLE p6 ALTER COLUMN a TYPE time(7)";
    let each = warned_twice("TIME(7)", 36);
    assert_eq!(executed_twice(&mut s, sql), [each.clone(), each], "{sql}");
    let sql = "ALTER TABLE p6 ALTER COLUMN a TYPE time(7), ALTER COLUMN zz TYPE time(8)";
    let each = vec![
        bound(&format!("TIME(7) {SUFFIX}"), 36),
        error("42703 column \"zz\" of relation \"p6\" does not exist"),
    ];
    assert_eq!(executed_twice(&mut s, sql), [each.clone(), each], "{sql}");
}

#[test]
fn a_long_prepared_retype_warns_at_its_execution() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "CREATE TABLE p7 (a time, b time)");
    // past the length the plan cache keeps
    let pad = "x".repeat(4200);
    let sql = format!("ALTER TABLE p7 ALTER COLUMN a TYPE time(7) /* {pad} */");
    assert_eq!(
        extended(&mut s, &sql),
        (vec![], warned_twice("TIME(7)", 36)),
        "long retype"
    );
    let sql = format!(
        "ALTER TABLE p7 ALTER COLUMN b TYPE time(8), ALTER COLUMN zz TYPE time(7) /* {pad} */"
    );
    assert_eq!(
        extended(&mut s, &sql),
        (
            vec![],
            vec![
                bound(&format!("TIME(8) {SUFFIX}"), 36),
                error("42703 column \"zz\" of relation \"p7\" does not exist"),
            ]
        ),
        "long retype, then a missing column"
    );
}

#[test]
fn a_role_that_does_not_own_the_table_gets_only_the_refusal() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "CREATE TABLE p8 (a time, b time)",
        "CREATE ROLE nobody LOGIN",
        "GRANT ALL ON p8 TO nobody",
        "SET ROLE nobody",
    ] {
        ok(&mut s, sql);
    }
    let refused = vec![error("42501 must be owner of table p8")];
    for sql in [
        "ALTER TABLE p8 ALTER COLUMN a TYPE time(7)",
        "ALTER TABLE p8 ALTER COLUMN a TYPE time(7), ALTER COLUMN zz TYPE time(8)",
        "ALTER TABLE IF EXISTS p8 ALTER COLUMN a TYPE time(7)",
    ] {
        assert_eq!(answered(&query(&mut s, sql)), refused, "{sql}");
    }
    let sql = "ALTER TABLE p8 ALTER COLUMN a TYPE time(7)";
    assert_eq!(extended(&mut s, sql), (vec![], refused), "{sql}");
}
