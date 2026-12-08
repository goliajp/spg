//! 9.2.0 — a domain's quoted DEFAULT is read by the base type's input when the domain is made.
//!
//! PostgreSQL 18.6 refuses `CREATE DOMAIN d AS date DEFAULT 'nope'` (22007, at the literal); SPG
//! created the domain and left the refusal to the first row that took the default. The type's
//! modifier is not applied, so `varchar(2) DEFAULT 'abc'` is created, and neither is a CHECK.
//! Every expected answer is PostgreSQL 18.6's, measured over the wire.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{at, refused};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_domain_default_is_read_as_the_base_type() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    let date = |text: &str| {
        (
            "22007",
            format!("invalid input syntax for type date: \"{text}\""),
        )
    };
    let integer = |text: &str| {
        (
            "22P02",
            format!("invalid input syntax for type integer: \"{text}\""),
        )
    };
    for (sql, literal, (code, msg)) in [
        (
            "CREATE DOMAIN dd AS date DEFAULT 'nope'",
            "'nope'",
            date("nope"),
        ),
        (
            "CREATE DOMAIN dd AS date DEFAULT 'nope' NOT NULL",
            "'nope'",
            date("nope"),
        ),
        (
            "CREATE DOMAIN dd AS date DEFAULT ('nope')",
            "'nope'",
            date("nope"),
        ),
        (
            "CREATE DOMAIN dd AS date DEFAULT 'nope'::date",
            "'nope'",
            date("nope"),
        ),
        (
            "CREATE DOMAIN dd AS date DEFAULT E'nope'",
            "E'nope'",
            date("nope"),
        ),
        (
            "CREATE DOMAIN dd AS int DEFAULT 'x' CHECK (VALUE > 0)",
            "'x'",
            integer("x"),
        ),
        (
            "CREATE DOMAIN dd AS int DEFAULT 'today'",
            "'today'",
            integer("today"),
        ),
        (
            "CREATE DOMAIN dd AS timestamp DEFAULT 'nope'",
            "'nope'",
            (
                "22007",
                "invalid input syntax for type timestamp: \"nope\"".into(),
            ),
        ),
        (
            "CREATE DOMAIN dd AS interval DEFAULT 'nope'",
            "'nope'",
            (
                "22007",
                "invalid input syntax for type interval: \"nope\"".into(),
            ),
        ),
        (
            "CREATE DOMAIN dd AS boolean DEFAULT 'nope'",
            "'nope'",
            (
                "22P02",
                "invalid input syntax for type boolean: \"nope\"".into(),
            ),
        ),
        (
            "CREATE DOMAIN dd AS numeric(3) DEFAULT 'abc'",
            "'abc'",
            (
                "22P02",
                "invalid input syntax for type numeric: \"abc\"".into(),
            ),
        ),
        (
            "CREATE DOMAIN dd AS date DEFAULT '2020-13-01'",
            "'2020-13-01'",
            (
                "22008",
                "date/time field value out of range: \"2020-13-01\"".into(),
            ),
        ),
        (
            "CREATE DOMAIN dd AS int DEFAULT '99999999999'",
            "'99999999999'",
            (
                "22003",
                "value \"99999999999\" is out of range for type integer".into(),
            ),
        ),
    ] {
        assert_eq!(
            refused(&mut s, sql),
            (code.into(), msg, Some(at(sql, literal))),
            "{sql}"
        );
    }
    for sql in [
        "CREATE DOMAIN d1 AS date DEFAULT 'today'",
        "CREATE DOMAIN d2 AS date DEFAULT 'epoch'",
        "CREATE DOMAIN d3 AS varchar(2) DEFAULT 'abc'",
        "CREATE DOMAIN d4 AS char(1) DEFAULT 'abc'",
        "CREATE DOMAIN d5 AS numeric(3) DEFAULT '12345'",
        "CREATE DOMAIN d6 AS int DEFAULT '7' CHECK (VALUE > 10)",
    ] {
        ok(&mut s, sql);
    }
    // a domain over a domain reads it as the scalar type beneath
    let sql = "CREATE DOMAIN d7 AS d2 DEFAULT 'nope'";
    assert_eq!(
        refused(&mut s, sql),
        ("22007".into(), date("nope").1, Some(at(sql, "'nope'"))),
        "{sql}"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(typname, ',' ORDER BY typname) FROM pg_type \
             WHERE typname IN ('dd', 'd1', 'd2', 'd3', 'd4', 'd5', 'd6', 'd7')"
        ),
        "d1,d2,d3,d4,d5,d6"
    );
}

#[test]
fn a_domain_default_is_read_in_the_session_date_order() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    let out_of_range = |sql: &str, text: &str| {
        (
            "22008".to_owned(),
            format!("date/time field value out of range: \"{text}\""),
            Some(at(sql, &format!("'{text}'"))),
        )
    };
    ok(&mut s, "SET datestyle = 'ISO, DMY'");
    for sql in [
        "CREATE DOMAIN d1 AS date DEFAULT '13/01/2024'",
        "CREATE DOMAIN d2 AS timestamp DEFAULT '13/01/2024 10:00'",
        "CREATE DOMAIN d3 AS timestamptz DEFAULT '13/01/2024 10:00'",
        "CREATE TABLE t1 (x d1)",
        "INSERT INTO t1 DEFAULT VALUES",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT x FROM t1"), "2024-01-13");
    ok(&mut s, "CREATE DOMAIN dd AS date DEFAULT '05/01/2024'");
    ok(&mut s, "SET datestyle = 'ISO, MDY'");
    ok(&mut s, "SET TIME ZONE 'UTC'");
    // the domain keeps the value it read, whatever DateStyle a later use runs under
    ok(&mut s, "CREATE TABLE t2 (w d1, x d2, y d3, z dd)");
    ok(&mut s, "INSERT INTO t2 DEFAULT VALUES");
    assert_eq!(
        one(
            &mut s,
            "SELECT w || '|' || x || '|' || y || '|' || z FROM t2"
        ),
        "2024-01-13|2024-01-13 10:00:00|2024-01-13 10:00:00+00|2024-01-05"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(typdefault, ' ' ORDER BY typname) FROM pg_type \
             WHERE typname IN ('d1', 'd2', 'd3', 'dd')"
        ),
        "'2024-01-13'::date '2024-01-13 10:00:00'::timestamp without time zone \
         '2024-01-13 10:00:00+00'::timestamp with time zone '2024-01-05'::date"
    );
    ok(&mut s, "CREATE DOMAIN d5 AS date DEFAULT '01/13/2024'");
    let sql = "CREATE DOMAIN d6 AS date DEFAULT '13/01/2024'";
    assert_eq!(refused(&mut s, sql), out_of_range(sql, "13/01/2024"));
    ok(&mut s, "SET datestyle = 'German'");
    ok(&mut s, "CREATE DOMAIN d7 AS date DEFAULT '13.01.2024'");
    ok(&mut s, "SET datestyle = 'ISO, YMD'");
    ok(&mut s, "CREATE DOMAIN d9 AS date DEFAULT '24/01/13'");
    let sql = "CREATE DOMAIN d10 AS date DEFAULT '13/01/2024'";
    assert_eq!(refused(&mut s, sql), out_of_range(sql, "13/01/2024"));
}
