//! 9.2.0 — time, timetz and interval types written with more than six
//! fractional digits keep precision 6, and PostgreSQL 18.6 warns as it does
//! for timestamp: a column twice (bound with the type name's position, then
//! described), an added column once more for each child it reaches, a cast,
//! a domain's base type and a composite type's attribute once each. SPG kept
//! precision 6 and said nothing. Every expected answer is PostgreSQL 18.6's
//! to the same statements, in the same order, measured over the wire.

use std::net::TcpStream;

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::query;
use crate::e2e_table_locks_920::unique_dir;
use crate::e2e_timestamp_column_precision_920::{answered, bound, described, error, extended};

const SUFFIX: &str = "precision reduced to maximum allowed, 6";

fn time(n: u32) -> String {
    format!("TIME({n}) {SUFFIX}")
}

fn timetz(n: u32) -> String {
    format!("TIME({n}) WITH TIME ZONE {SUFFIX}")
}

fn interval(n: u32) -> String {
    format!("INTERVAL({n}) {SUFFIX}")
}

fn timestamp(n: u32) -> String {
    format!("TIMESTAMP({n}) {SUFFIX}")
}

/// Column declarations, prefixed `p`, and PostgreSQL's answers.
fn column_cases(p: &str) -> Vec<(String, Vec<String>)> {
    let created = || "COMPLETE CREATE TABLE".to_string();
    // `{p}` is one character, so every position here is PostgreSQL's
    let all = [
        (time(7), 20),
        (timetz(8), 31),
        (interval(7), 44),
        (interval(7), 59),
        (interval(9), 81),
        (timetz(7), 110),
        (time(7), 136),
        (interval(7), 165),
    ];
    let mut many: Vec<String> = all.iter().map(|(m, at)| bound(m, *at)).collect();
    many.extend(all.iter().map(|(m, _)| described(m)));
    many.push(created());
    vec![
        (
            format!(
                "CREATE TABLE {p}1 (a time(7), b timetz(8), c interval(7), d interval second(7), \
                 e interval day to second(9), f time(7) with time zone, \
                 g time(7) without time zone, h interval minute to second(7))"
            ),
            many,
        ),
        (
            format!("CREATE TABLE {p}3 (a time(7), x nonexistent_t, b interval(7))"),
            vec![
                bound(&time(7), 20),
                error("42704 type \"nonexistent_t\" does not exist"),
            ],
        ),
        (
            format!("CREATE TABLE {p}4 (a time(7), a int)"),
            vec![
                bound(&time(7), 20),
                error("42701 column \"a\" specified more than once"),
            ],
        ),
        (
            format!("CREATE TABLE {p}5 (a interval second(7) DEFAULT 'nope')"),
            vec![
                bound(&interval(7), 20),
                described(&interval(7)),
                error("22007 invalid input syntax for type interval: \"nope\""),
            ],
        ),
        (
            format!("CREATE TABLE {p}7 (a time(7)[], b interval(7)[])"),
            vec![
                bound(&time(7), 20),
                bound(&interval(7), 33),
                described(&time(7)),
                described(&interval(7)),
                created(),
            ],
        ),
        (
            format!("CREATE TABLE {p}8 (a time(300), b interval(300), c timetz(1000))"),
            vec![
                bound(&time(300), 20),
                bound(&interval(300), 33),
                bound(&timetz(1000), 50),
                described(&time(300)),
                described(&interval(300)),
                described(&timetz(1000)),
                created(),
            ],
        ),
        (
            format!("CREATE SCHEMA {p}s CREATE TABLE n1 (a time(7), b interval(8))"),
            vec![
                bound(&time(7), 37),
                bound(&interval(8), 48),
                described(&time(7)),
                described(&interval(8)),
                "COMPLETE CREATE SCHEMA".into(),
            ],
        ),
    ]
}

/// ADD COLUMN on `{p}p`, whose child `{p}c` has a child `{p}g`: bound, described,
/// then once for each table below, a failing default stopping before them.
fn alter_cases(p: &str) -> Vec<(String, Vec<String>)> {
    let altered = || "COMPLETE ALTER TABLE".to_string();
    let reached = |m: &str, below: usize| {
        let mut w = vec![bound(m, 29), described(m)];
        w.extend((0..below).map(|_| described(m)));
        w
    };
    vec![
        (
            format!("ALTER TABLE {p}2 ADD COLUMN b time(7)"),
            [reached(&time(7), 0), vec![altered()]].concat(),
        ),
        (
            format!("ALTER TABLE {p}2 ADD COLUMN c interval(7)"),
            [reached(&interval(7), 0), vec![altered()]].concat(),
        ),
        (
            format!("ALTER TABLE {p}2 ADD COLUMN d timetz(7)"),
            [reached(&timetz(7), 0), vec![altered()]].concat(),
        ),
        (
            format!("ALTER TABLE {p}2 ADD COLUMN e timestamp(7)"),
            [reached(&timestamp(7), 0), vec![altered()]].concat(),
        ),
        (
            format!("ALTER TABLE {p}2 ADD COLUMN g time(7) DEFAULT 'nope'"),
            [
                reached(&time(7), 0),
                vec![error("22007 invalid input syntax for type time: \"nope\"")],
            ]
            .concat(),
        ),
        (
            format!("ALTER TABLE {p}p ADD COLUMN x time(7)"),
            [reached(&time(7), 2), vec![altered()]].concat(),
        ),
        (
            format!("ALTER TABLE {p}c ADD COLUMN y interval(8)"),
            [reached(&interval(8), 1), vec![altered()]].concat(),
        ),
        (
            format!("ALTER TABLE {p}p ADD COLUMN z time(7) DEFAULT 'nope'"),
            [
                reached(&time(7), 0),
                vec![error("22007 invalid input syntax for type time: \"nope\"")],
            ]
            .concat(),
        ),
        (
            format!("ALTER TABLE {p}m ADD COLUMN x timestamp(7)"),
            [
                reached(&timestamp(7), 1),
                vec![format!(
                    "NOTICE 00000 merging definition of column \"x\" for child \"{p}mc\""
                )],
                vec![altered()],
            ]
            .concat(),
        ),
        (
            format!("ALTER TABLE {p}d ADD COLUMN x timestamp(7)"),
            [
                reached(&timestamp(7), 1),
                vec![error(&format!(
                    "42804 child table \"{p}dc\" has different type for column \"x\""
                ))],
            ]
            .concat(),
        ),
    ]
}

/// The tables `alter_cases` alters.
fn hierarchy(p: &str) -> Vec<String> {
    vec![
        format!("CREATE TABLE {p}2 (a int)"),
        format!("CREATE TABLE {p}p (a int)"),
        format!("CREATE TABLE {p}c () INHERITS ({p}p)"),
        format!("CREATE TABLE {p}g () INHERITS ({p}c)"),
        format!("CREATE TABLE {p}m (a int)"),
        format!("CREATE TABLE {p}mc (x timestamp(6)) INHERITS ({p}m)"),
        format!("CREATE TABLE {p}d (a int)"),
        format!("CREATE TABLE {p}dc (x timestamp(3)) INHERITS ({p}d)"),
    ]
}

/// Casts and interval literals warn once each, as the statement is parsed.
/// PostgreSQL places each warning at the type name; SPG sends no position
/// for them, as for a timestamp cast, so only those positions are left out.
fn cast_cases() -> Vec<(String, Vec<String>)> {
    vec![
        (
            "SELECT '01:02:03.1234567'::time(7), '01:02:03.1234567+00'::timetz(7), \
             '1.1234567 sec'::interval(7), '1.1234567'::interval second(7), \
             CAST('1' AS interval day to second(8))"
                .into(),
            vec![
                described(&time(7)),
                described(&timetz(7)),
                described(&interval(7)),
                described(&interval(7)),
                described(&interval(8)),
            ],
        ),
        (
            "SELECT '01:02:03'::time(7) with time zone, '01:02:03'::time(9) without time zone"
                .into(),
            vec![described(&timetz(7)), described(&time(9))],
        ),
        (
            "SELECT INTERVAL '1' SECOND(7), INTERVAL '1.1234567' SECOND(7)".into(),
            vec![described(&interval(7)), described(&interval(7))],
        ),
    ]
}

/// A domain's base type and each composite attribute warn once, as the
/// statement runs: after the name is found free, a domain at its base type's
/// position before its checks, a composite's attributes without a position
/// after duplicate names and up to the first type not found.
fn type_cases(p: &str) -> Vec<(String, Vec<String>)> {
    let domain = || "COMPLETE CREATE DOMAIN".to_string();
    let typed = || "COMPLETE CREATE TYPE".to_string();
    let exists = |name: &str| error(&format!("42710 type \"{p}{name}\" already exists"));
    vec![
        (
            format!("CREATE DOMAIN {p}dd AS timestamp(7)"),
            vec![bound(&timestamp(7), 22), domain()],
        ),
        (
            format!("CREATE DOMAIN {p}dd AS timestamp(7)"),
            vec![exists("dd")],
        ),
        (
            format!("CREATE DOMAIN {p}dd2 AS time(8) CHECK (VALUE IS NOT NULL)"),
            vec![bound(&time(8), 23), domain()],
        ),
        (
            format!("CREATE DOMAIN {p}dd3 AS interval(7)"),
            vec![bound(&interval(7), 23), domain()],
        ),
        (
            format!("CREATE DOMAIN {p}dd4 AS time(7) CHECK (nocol > 0)"),
            vec![
                bound(&time(7), 23),
                error("42703 column \"nocol\" does not exist"),
            ],
        ),
        (
            format!(
                "CREATE TYPE {p}ct AS (a timestamp(7), b time(7), c interval(8), d timestamptz(9))"
            ),
            vec![
                described(&timestamp(7)),
                described(&time(7)),
                described(&interval(8)),
                described(&format!("TIMESTAMP(9) WITH TIME ZONE {SUFFIX}")),
                typed(),
            ],
        ),
        (
            format!("CREATE TYPE {p}ct AS (a time(7))"),
            vec![exists("ct")],
        ),
        (
            format!("CREATE TYPE {p}ct2 AS (a time(7), a int)"),
            vec![error("42701 column \"a\" specified more than once")],
        ),
        (
            format!("CREATE TYPE {p}ct3 AS (a time(7), b nonexistent_q, c interval(7))"),
            vec![
                described(&time(7)),
                error("42704 type \"nonexistent_q\" does not exist"),
            ],
        ),
    ]
}

/// A warning's position dropped, where SPG sends none yet.
fn unplaced(got: Vec<String>) -> Vec<String> {
    got.into_iter()
        .map(|m| match m.rsplit_once(" @") {
            Some((head, _)) if m.starts_with("WARNING") => head.to_string(),
            _ => m,
        })
        .collect()
}

const PARSED: &str = "PARSED";

/// What `sql` answers: for the extended protocol, what Parse sent, then
/// [`PARSED`], then what Execute sent.
type Run<'a> = &'a dyn Fn(&mut TcpStream, &str) -> Vec<String>;

fn run_all(s: &mut TcpStream, p: &str, extended_protocol: bool, run: Run<'_>) {
    // statements warn as they run, so Parse sends nothing
    let ran = |expected: Vec<String>| {
        if extended_protocol {
            [vec![PARSED.to_string()], expected].concat()
        } else {
            expected
        }
    };
    for (sql, expected) in column_cases(p) {
        assert_eq!(run(s, &sql), ran(expected), "{sql}");
    }
    for sql in hierarchy(p) {
        assert_eq!(
            run(s, &sql),
            ran(vec!["COMPLETE CREATE TABLE".into()]),
            "{sql}"
        );
    }
    for (sql, expected) in alter_cases(p) {
        assert_eq!(run(s, &sql), ran(expected), "{sql}");
    }
    for (sql, expected) in type_cases(p) {
        assert_eq!(run(s, &sql), ran(expected), "{sql}");
    }
    for (sql, mut expected) in cast_cases() {
        if extended_protocol {
            expected.push(PARSED.into());
        }
        expected.push("COMPLETE SELECT 1".into());
        assert_eq!(unplaced(run(s, &sql)), expected, "{sql}");
    }
}

#[test]
fn time_and_interval_precision_over_six_warns_as_postgres_does() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    run_all(&mut s, "s", false, &|s, sql| answered(&query(s, sql)));
    run_all(&mut s, "e", true, &|s, sql| {
        let (parsed, executed) = extended(s, sql);
        [parsed, vec![PARSED.into()], executed].concat()
    });
    // each column keeps precision 6
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(format_type(atttypid, atttypmod), ',' ORDER BY attnum) \
             FROM pg_attribute WHERE attrelid = 's1'::regclass AND attnum > 0"
        ),
        "time(6) without time zone,time(6) with time zone,interval(6),interval second(6),\
         interval day to second(6),time(6) with time zone,time(6) without time zone,\
         interval minute to second(6)"
    );
    // the child merged with keeps its own column, and the refused one got none
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(attrelid::regclass || '.' || attname || ':' || \
             format_type(atttypid, atttypmod), ',' ORDER BY attrelid::regclass::text, attnum) \
             FROM pg_attribute WHERE attrelid IN ('smc'::regclass, 'sd'::regclass) AND attnum > 0"
        ),
        "sd.a:integer,smc.a:integer,smc.x:timestamp(6) without time zone"
    );
}
