//! 9.2.0 — json and xml have no ordering or equality in PostgreSQL 18.6,
//! which refuses them as a sort or grouping key with 42883; SPG sorted
//! and grouped their text. jsonb, and json cast to text, are keys as ever.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn json_and_xml_are_no_sort_or_grouping_keys() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE j (id int, d json, b jsonb, x xml)",
        "INSERT INTO j VALUES (1, '{\"a\":1}', '{\"a\":1}', '<a/>'), (2, '[2]', '[2]', '<b/>')",
    ] {
        e.execute(sql).unwrap();
    }
    let ordering = "could not identify an ordering operator for type";
    let equality = "could not identify an equality operator for type";
    for (sql, refusal) in [
        ("SELECT id FROM j ORDER BY d", alloc_fmt(ordering, "json")),
        ("SELECT DISTINCT d FROM j", alloc_fmt(equality, "json")),
        (
            "SELECT d, count(*) FROM j GROUP BY d",
            alloc_fmt(equality, "json"),
        ),
        (
            "SELECT d FROM j UNION SELECT d FROM j",
            alloc_fmt(equality, "json"),
        ),
        (
            "SELECT count(DISTINCT d) FROM j",
            alloc_fmt(equality, "json"),
        ),
        (
            "SELECT array_agg(d ORDER BY d) FROM j",
            alloc_fmt(ordering, "json"),
        ),
        (
            "SELECT min(id) OVER (PARTITION BY d) FROM j",
            alloc_fmt(equality, "json"),
        ),
        (
            "SELECT row_number() OVER (ORDER BY d) FROM j",
            alloc_fmt(ordering, "json"),
        ),
        ("SELECT x FROM j ORDER BY x", alloc_fmt(ordering, "xml")),
        ("SELECT DISTINCT x FROM j", alloc_fmt(equality, "xml")),
    ] {
        let got = e.execute(sql).unwrap_err().to_string();
        assert!(got.contains(&refusal), "{sql}: {got}");
    }
    for (sql, want) in [
        ("SELECT id FROM j ORDER BY b", "2\n1"),
        ("SELECT id FROM j ORDER BY d::text", "2\n1"),
        ("SELECT count(*) FROM j GROUP BY d::text ORDER BY 1", "1\n1"),
        (
            "SELECT d FROM j UNION ALL SELECT d FROM j ORDER BY 1::int LIMIT 0",
            "",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}

fn alloc_fmt(head: &str, ty: &str) -> String {
    format!("{head} {ty}")
}
