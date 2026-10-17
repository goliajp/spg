//! 9.2.0 — `(f(x)).*` and `(f(x)).field` over a FROM, through the server:
//! the read path took a field of a set-returning call for a scalar call and
//! answered `function jsonb_each(json) does not exist`, and a Describe
//! named one text column for a function's whole row.

use crate::common;
use crate::e2e_pg_extended::{local_spawn, open, read_until_ready, send_query, unique_tmpdir};
use crate::e2e_user_type_wire_920::{described, simple, text};

#[test]
fn a_set_returning_calls_fields_reach_a_client() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE TABLE j (id int, d jsonb)",
        r#"INSERT INTO j VALUES (1, '{"a":1,"b":"q"}'), (2, '{"c":null}')"#,
        "CREATE FUNCTION kv(n int) RETURNS TABLE(k int, v text) LANGUAGE sql AS 'SELECT n, ''x'''",
    ] {
        simple(&mut s, sql);
    }
    let cells = |rows: Vec<Vec<Option<Vec<u8>>>>| -> Vec<String> {
        let row = |r: &Vec<Option<Vec<u8>>>| r.iter().map(text).collect::<Vec<_>>().join("|");
        rows.iter().map(row).collect()
    };
    let (_, rows) = simple(
        &mut s,
        "SELECT id, (jsonb_each(d)).key FROM j ORDER BY 1, 2",
    );
    assert_eq!(cells(rows), ["1|a", "1|b", "2|c"]);
    let (_, rows) = simple(
        &mut s,
        "SELECT id, upper((jsonb_each_text(d)).key) FROM j ORDER BY 1, 2",
    );
    assert_eq!(cells(rows), ["1|A", "1|B", "2|C"]);
    // int4, text and jsonb; a function's declared columns
    assert_eq!(
        described(&mut s, "SELECT id, (jsonb_each(d)).* FROM j"),
        [23, 25, 3802]
    );
    assert_eq!(
        described(&mut s, "SELECT id, (kv(id)).* FROM j"),
        [23, 23, 25]
    );
    assert_eq!(
        described(&mut s, "SELECT * FROM pg_options_to_table(ARRAY['a=1'])"),
        [25, 25]
    );
    // a `.*` of no record type is PG's wrong-object-type refusal
    send_query(&mut s, "SELECT (id).* FROM j");
    let refusal = read_until_ready(&mut s)
        .into_iter()
        .find(|m| m.ty == b'E')
        .unwrap();
    let body = String::from_utf8_lossy(&refusal.body);
    assert!(
        body.contains("C42809") && body.contains("type integer is not composite"),
        "{body}"
    );
}

/// The streaming lanes, sorted or not, project each row once, so a field
/// of a set-returning call nested in an item has to send them back.
#[test]
fn a_nested_set_returning_call_keeps_the_sorted_lanes_away() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE TABLE j (id int PRIMARY KEY, d jsonb)",
        "INSERT INTO j SELECT g, jsonb_build_object('k' || g, g) FROM generate_series(1, 3000) g",
        "ANALYZE j",
    ] {
        simple(&mut s, sql);
    }
    let cases: &[(&str, &[&str])] = &[
        (
            "SELECT id, (jsonb_each(d)).key FROM j ORDER BY id LIMIT 3",
            &["1|k1", "2|k2", "3|k3"],
        ),
        (
            "SELECT id, (jsonb_each(d)).key FROM j ORDER BY id DESC LIMIT 3",
            &["3000|k3000", "2999|k2999", "2998|k2998"],
        ),
        (
            "SELECT (jsonb_each(d)).key FROM j ORDER BY id LIMIT 3 OFFSET 5",
            &["k6", "k7", "k8"],
        ),
        (
            "SELECT count(*) FROM (SELECT id, (jsonb_each(d)).key FROM j ORDER BY id) s",
            &["3000"],
        ),
        (
            "SELECT id, upper((jsonb_each_text(d)).key) FROM j WHERE id < 4 ORDER BY id",
            &["1|K1", "2|K2", "3|K3"],
        ),
        (
            "SELECT id, (jsonb_each(d)).key FROM j WHERE id = 7",
            &["7|k7"],
        ),
    ];
    for (sql, want) in cases {
        let (_, rows) = simple(&mut s, sql);
        let got: Vec<String> = rows
            .iter()
            .map(|r| r.iter().map(text).collect::<Vec<_>>().join("|"))
            .collect();
        assert_eq!(got, *want, "{sql}");
    }
}
