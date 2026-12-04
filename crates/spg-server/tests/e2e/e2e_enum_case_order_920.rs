//! 9.2.0 — an enum value that comes out of a CASE, COALESCE, NULLIF,
//! GREATEST, LEAST or a bare subquery keeps its enum type, so ORDER BY sorts
//! it in declaration order. SPG sorted it as text, by the label's spelling.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_enum_out_of_an_expression_sorts_by_the_enum() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TYPE mood AS ENUM ('sad', 'ok', 'happy')");
    ok(&mut s, "ALTER TYPE mood ADD VALUE 'meh' BEFORE 'ok'");
    ok(&mut s, "CREATE TABLE em (id int, m mood)");
    ok(
        &mut s,
        "INSERT INTO em VALUES (1, 'happy'), (2, 'sad'), (3, 'meh'), (4, 'ok')",
    );
    let order = |by: &str| {
        format!("SELECT string_agg(id::text, ',') FROM (SELECT id FROM em ORDER BY {by}) x")
    };
    for (by, want) in [
        ("(CASE WHEN id > 0 THEN m END)", "2,3,4,1"),
        ("(CASE id WHEN 1 THEN m ELSE m END) DESC", "1,4,3,2"),
        ("CASE WHEN id > 2 THEN m ELSE 'happy' END, id", "3,4,1,2"),
        ("coalesce(m, 'ok')", "2,3,4,1"),
        ("coalesce(m, NULL)", "2,3,4,1"),
        ("nullif(m, 'ok')", "2,3,1,4"),
        ("greatest(m, 'sad')", "2,3,4,1"),
        ("least(m, 'happy')", "2,3,4,1"),
        ("(SELECT m)", "2,3,4,1"),
        ("(SELECT b.m FROM em b WHERE b.id = em.id)", "2,3,4,1"),
        ("CASE WHEN (SELECT true) THEN m END", "2,3,4,1"),
    ] {
        assert_eq!(one(&mut s, &order(by)), want, "{by}");
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT array_agg(id ORDER BY CASE WHEN id > 0 THEN m END)::text FROM em"
        ),
        "{2,3,4,1}"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT pg_typeof(nullif(m, 'ok'))::text || ',' || pg_typeof(greatest(m, 'sad'))::text FROM em LIMIT 1"
        ),
        "mood,mood"
    );
    let _ = child.kill();
    let _ = child.wait();
}
