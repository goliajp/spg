//! 9.2.0 — a view over ROWS FROM keeps it in its stored text. SPG wrote
//! `ROWS FROM (generate_series(…), …) AS g(a, b)` back as `FROM g`, so
//! the view failed with `relation "g" does not exist` and a `pg_dump` of
//! it could not be restored. Each item is now written back as it was
//! spelt, a set-returning call as itself. Expected rows are PostgreSQL
//! 18.6's.

use std::net::TcpStream;

use crate::common;
use crate::e2e_error_position_900::{open, query, run};

mod legacy_rows_from_alias;

/// Each `DataRow`'s columns joined with `|`, a NULL as empty.
fn rows(s: &mut TcpStream, sql: &str) -> Vec<String> {
    let msgs = query(s, sql);
    assert!(!msgs.iter().any(|m| m.ty == b'E'), "{sql}: refused");
    msgs.iter()
        .filter(|m| m.ty == b'D')
        .map(|d| {
            let n = u16::from_be_bytes([d.body[0], d.body[1]]) as usize;
            let (mut at, mut cols) = (2, Vec::new());
            for _ in 0..n {
                let len = i32::from_be_bytes(d.body[at..at + 4].try_into().unwrap());
                at += 4;
                if len < 0 {
                    cols.push(String::new());
                    continue;
                }
                let len = len as usize;
                cols.push(String::from_utf8_lossy(&d.body[at..at + len]).into_owned());
                at += len;
            }
            cols.join("|")
        })
        .collect()
}

const ANSWERS: &[(&str, &[&str])] = &[
    ("SELECT * FROM r1", &["1|3", "2|4", "|5"]),
    ("SELECT * FROM r4", &["1|7|a|1", "2||b|2", "||c|3"]),
    ("SELECT * FROM r5", &["1|1", "2|2", "|3"]),
    ("SELECT * FROM r6", &["a|1", "b|"]),
];

fn check(s: &mut TcpStream, when: &str) {
    for (sql, want) in ANSWERS {
        assert_eq!(rows(s, sql), *want, "{sql} {when}");
    }
    // each item as it was spelt
    for (view, item) in [
        ("r4", "string_to_table('a,b,c'::text, ','::text)"),
        ("r5", "ROWS FROM(jsonb_array_elements("),
        (
            "r6",
            "ROWS FROM(regexp_split_to_table('a b'::text, ' '::text)",
        ),
    ] {
        let text = rows(s, &format!("SELECT pg_get_viewdef('{view}')")).concat();
        assert!(text.contains(item), "{text} {when}");
    }
}

#[test]
fn a_rows_from_view_keeps_its_items() {
    let dir = common::tmp_base().join(format!("spg-e2e-rows-from-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("spg.db");
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&db)
        .with_pgwire()
        .spawn();
    let child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE VIEW r1 AS SELECT * FROM ROWS FROM (generate_series(1, 2), \
         generate_series(3, 5)) AS g(a, b)",
        "CREATE VIEW r4 AS SELECT * FROM ROWS FROM (generate_series(1, 2), unnest(array[7]), \
         string_to_table('a,b,c', ',')) WITH ORDINALITY AS g(a, b, c, o)",
        "CREATE VIEW r5 AS SELECT * FROM ROWS FROM (jsonb_array_elements('[1, 2]'), \
         generate_series(1, 3)) AS g(j, n)",
        "CREATE VIEW r6 AS SELECT * FROM ROWS FROM (regexp_split_to_table('a b', ' '), \
         generate_series(1, 1)) AS g(w, n)",
    ] {
        run(&mut s, sql);
    }
    check(&mut s, "before a restart");
    drop(s);
    drop(child);
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&db)
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    check(&mut s, "after a restart");
}

#[test]
fn rows_from_view_stars_use_bound_output_columns() {
    let dir = common::tmp_base().join(format!("spg-e2e-rows-from-columns-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("spg.db");

    for reopened in [false, true] {
        let (raw, addrs) = common::ServerBuilder::new()
            .arg_path(&db)
            .with_pgwire()
            .spawn();
        let _child = common::ChildGuard(raw);
        let mut s = open(addrs.pgwire.as_ref().unwrap());
        if !reopened {
            for sql in [
                "CREATE TABLE rows (unrelated integer)",
                "CREATE VIEW rf_star AS SELECT * FROM ROWS FROM (generate_series(1, 2), unnest(ARRAY['a']))",
                "CREATE VIEW rf_named AS SELECT z.* FROM ROWS FROM (generate_series(1, 2), \
                 unnest(ARRAY['a'])) WITH ORDINALITY AS z(i)",
                "CREATE VIEW rf_split AS SELECT * FROM ROWS FROM (generate_series(1, 2), \
                 string_to_table('a,b', ','), unnest(string_to_array('x,y', ','))) AS zipper",
                "CREATE VIEW rf_empty AS SELECT * FROM ROWS FROM (generate_series(NULL::integer, 2), \
                 unnest(ARRAY[]::bigint[]), unnest(ARRAY[NULL::integer])) AS z(i, empty_big, null_int)",
                "CREATE VIEW rf_single_alias AS SELECT * FROM ROWS FROM (generate_series(1, 2)) AS solo",
                "CREATE VIEW rf_ambiguous(x, y) AS SELECT * FROM ROWS FROM (generate_series(1, 2), \
                 generate_series(3, 4))",
            ] {
                run(&mut s, sql);
            }
        }
        check_bound_columns(&mut s);
    }
}

fn check_bound_columns(s: &mut TcpStream) {
    assert_eq!(
        rows(
            s,
            "SELECT definition FROM pg_views WHERE viewname = 'rf_star'"
        ),
        [
            " SELECT generate_series,\n    unnest\n   FROM ROWS FROM(generate_series(1, 2), \
          unnest(ARRAY['a'::text])) generate_series(generate_series, unnest);"
        ]
    );
    assert_eq!(
        rows(s, "SELECT pg_get_viewdef('rf_named'::regclass, true)"),
        [
            " SELECT i,\n    unnest,\n    ordinality\n   FROM ROWS FROM(generate_series(1, 2), \
          unnest(ARRAY['a'::text])) WITH ORDINALITY z(i, unnest, ordinality);"
        ]
    );
    assert_eq!(
        rows(s, "SELECT * FROM rf_named ORDER BY i"),
        ["1|a|1", "2||2"]
    );
    assert_eq!(
        rows(
            s,
            "SELECT string_to_table, unnest FROM rf_split ORDER BY generate_series"
        ),
        ["a|x", "b|y"]
    );
    assert_eq!(
        rows(
            s,
            "SELECT column_name, data_type FROM information_schema.columns \
         WHERE table_name = 'rf_empty' ORDER BY ordinal_position"
        ),
        ["i|integer", "empty_big|bigint", "null_int|integer"]
    );
    assert_eq!(rows(s, "SELECT * FROM rf_empty"), ["||"]);
    let single = rows(s, "SELECT pg_get_viewdef('rf_single_alias')");
    assert!(single[0].contains("SELECT *"), "{single:?}");
    assert_eq!(rows(s, "SELECT * FROM rf_single_alias"), ["1", "2"]);
    let ambiguous = rows(s, "SELECT pg_get_viewdef('rf_ambiguous')");
    assert!(ambiguous[0].contains("SELECT *"), "{ambiguous:?}");
    assert_eq!(
        rows(s, "SELECT * FROM rf_ambiguous ORDER BY x"),
        ["1|3", "2|4"]
    );
}
