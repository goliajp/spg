//! 9.2.0 — the columns of a LATERAL subquery that reads the outer row have
//! the types of what they compute, as on PostgreSQL 18.6. SPG could not run
//! such a subquery to learn its columns and typed every one as text, so a
//! timestamptz came back without its offset and a jsonb as json. A
//! function item's whole row is the value the function returns, which SPG
//! lost when the item was joined or its column renamed.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::refused;
use crate::e2e_from_item_describe_wire_v7410::describe_and_run;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_lateral_item_keeps_its_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "SET TimeZone = 'UTC'");
    ok(
        &mut s,
        "CREATE TABLE lt (id int, j jsonb, at timestamptz, a int[])",
    );
    ok(
        &mut s,
        "INSERT INTO lt VALUES (2, '{\"k\": [1, 2]}', '2026-01-01 00:00+00', '{4,5}')",
    );
    for (sql, want) in [
        (
            "SELECT s.v FROM lt l, LATERAL (SELECT l.at AS v) s",
            "2026-01-01 00:00:00+00",
        ),
        (
            "SELECT s.v, pg_typeof(s.v) FROM lt l, LATERAL (SELECT l.j AS v) s",
            "{\"k\": [1, 2]}|jsonb",
        ),
        (
            "SELECT s.v, s.w FROM lt l, \
             LATERAL (SELECT l.at + interval '1 day' AS v, l.id + 1 AS w) s",
            "2026-01-02 00:00:00+00|3",
        ),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
    // a function item's whole row is its value, joined or not, whatever its
    // column is named; a subquery's is a record
    for (sql, want) in [
        (
            "SELECT x FROM lt l, LATERAL jsonb_array_elements(l.j -> 'k') x",
            &["1", "2"][..],
        ),
        ("SELECT u FROM unnest(ARRAY[4, 5]) AS u(v)", &["4", "5"]),
        (
            "SELECT u, u.v FROM lt l, LATERAL unnest(l.a) AS u(v)",
            &["4|4", "5|5"],
        ),
        (
            "SELECT u FROM lt l, LATERAL (SELECT * FROM unnest(l.a)) u",
            &["(4)", "(5)"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    // a Describe types them the same way, and arithmetic by its wider side
    for (sql, oids) in [
        (
            "SELECT s.v FROM lt l, LATERAL (SELECT l.at AS v) s",
            &[1184][..],
        ),
        ("SELECT q.c FROM lt l, LATERAL (SELECT l.id) AS q(c)", &[23]),
        (
            "SELECT q.v FROM lt l CROSS JOIN LATERAL (SELECT l.id * 2.5 AS v) AS q",
            &[1700],
        ),
        (
            "SELECT 1 * 2.5 AS a, 1 + 2::bigint AS b, 2::smallint + 1 AS c",
            &[1700, 20, 23],
        ),
        // `t.*` over several items is t's columns
        (
            "SELECT s.* FROM lt l, LATERAL (SELECT * FROM lt l2 WHERE l2.id = l.id) s",
            &[23, 3802, 1184, 1007],
        ),
        (
            "SELECT l.*, x.id FROM lt l JOIN lt x ON true",
            &[23, 3802, 1184, 1007, 23],
        ),
    ] {
        assert_eq!(describe_and_run(&mut s, sql, &[]).oids, oids, "{sql}");
    }
    // `schema.table.*` is the table's columns
    ok(&mut s, "CREATE TABLE u (k text, n numeric)");
    ok(&mut s, "INSERT INTO u VALUES ('a', 1.5)");
    for sql in [
        "SELECT public.u.* FROM public.u",
        "SELECT public.u.* FROM u",
        "SELECT public.u.* FROM lt l, public.u",
    ] {
        assert_eq!(ok(&mut s, sql), ["a|1.5"], "{sql}");
    }
    // a qualified column a function item lacks is named with its qualifier
    for (sql, message) in [
        (
            "SELECT u.nosuch FROM unnest(ARRAY[1]) u",
            "column u.nosuch does not exist",
        ),
        (
            "SELECT u.v FROM lt l, LATERAL unnest(l.a) u",
            "column u.v does not exist",
        ),
    ] {
        let (code, got, _) = refused(&mut s, sql);
        assert_eq!((code.as_str(), got.as_str()), ("42703", message), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
