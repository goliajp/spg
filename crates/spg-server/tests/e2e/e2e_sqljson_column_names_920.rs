//! 9.2.0 — an unaliased SQL/JSON or XML call names its column after the
//! function as written, wherever the name is read: a result, a view, a
//! table, an ORDER BY, an index. The answers are PostgreSQL 18.6's.

use crate::common::ChildGuard;
use crate::e2e_array_type_oids_v7400::row_description;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_call_with_its_own_syntax_names_its_column() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = ChildGuard(child);
    for sql in [
        "CREATE TABLE n3 (j jsonb)",
        "INSERT INTO n3 VALUES ('{\"a\":1}')",
        "CREATE VIEW n3v AS SELECT json_query(j, '$.a'), json_exists(j, '$.a') FROM n3",
        "CREATE TABLE n3t AS SELECT json_value(j, '$.a') FROM n3",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT json_query(j, '$.a') FROM n3", "json_query"),
        ("SELECT json_exists(j, '$.a') FROM n3", "json_exists"),
        ("SELECT json_value(j, '$.a') FROM n3", "json_value"),
        (
            "SELECT JSON_VALUE(j, '$.a' RETURNING int) FROM n3",
            "json_value",
        ),
        ("SELECT json_query(j, '$.a')::text FROM n3", "json_query"),
        ("SELECT (SELECT json_value(j, '$.a') FROM n3)", "json_value"),
        (
            "SELECT json_value(j, '$.a') FROM n3 UNION ALL SELECT 'x'",
            "json_value",
        ),
        ("SELECT * FROM n3v", "json_query json_exists"),
        ("SELECT * FROM n3t", "json_value"),
        ("SELECT xmlparse(DOCUMENT '<a/>')", "xmlparse"),
        (
            "SELECT xmlserialize(CONTENT '<a/>'::xml AS text)",
            "xmlserialize",
        ),
        ("SELECT xmlpi(NAME foo)", "xmlpi"),
        ("SELECT xmlroot('<a/>'::xml, VERSION '1.0')", "xmlroot"),
        ("SELECT '<a/>'::xml IS DOCUMENT", "?column?"),
        ("SELECT '1' IS JSON", "?column?"),
        ("SELECT 'a' SIMILAR TO 'a'", "?column?"),
    ] {
        let names: Vec<String> = row_description(&mut s, sql)
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(names.join(" "), want, "{sql}");
    }
    for (sql, want) in [
        (
            "SELECT json_value FROM (SELECT json_value(j, '$.a') FROM n3) q",
            "1",
        ),
        (
            "WITH w AS (SELECT json_query(j, '$.a') FROM n3) SELECT w.json_query FROM w",
            "1",
        ),
        (
            "SELECT json_value(j, '$.a') FROM n3 ORDER BY json_value",
            "1",
        ),
        (
            "SELECT row_to_json(q) FROM (SELECT json_value(j, '$.a') FROM n3) q",
            "{\"json_value\":\"1\"}",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
}

#[test]
fn an_index_over_such_a_call_is_named_after_it() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = ChildGuard(child);
    ok(&mut s, "CREATE TABLE n3i (j jsonb)");
    ok(&mut s, "CREATE INDEX ON n3i (json_value(j, '$.a'))");
    ok(&mut s, "CREATE INDEX ON n3i (json_query(j, '$.a'))");
    assert_eq!(
        one(
            &mut s,
            "SELECT indexname FROM pg_indexes WHERE tablename = 'n3i' ORDER BY 1"
        ),
        "n3i_json_query_idx,n3i_json_value_idx"
    );
}
