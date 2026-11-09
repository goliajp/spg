//! 9.2.0 — a subscript and an array constant in a definition, as
//! PostgreSQL 18.6's deparse prints them, which pg_dump copies: `a[1]`
//! bare on a column, `(ARRAY[1, 2])[1]` with what it reads in parentheses,
//! and a constant compared with an array column typed, `'{0}'::integer[]`.
//! SPG wrapped every subscript, `(a[1])`, and left the constant bare.

use spg_embedded::Database;
use spg_storage::Value;

#[test]
fn a_subscript_and_an_array_constant_print_as_postgresql_prints_them() {
    let mut db = Database::open_in_memory();
    db.execute(
        "CREATE TABLE sb (a int[], b int[], c int[] CHECK (c <> '{0}'), \
         d text[] CHECK (d <> '{x}' AND a[1] > 0))",
    )
    .unwrap();
    db.execute(
        "CREATE VIEW vsb AS SELECT a[1] AS p, a[1:2] AS q, (array[1,2])[1] AS r, \
         (a || b)[1] AS s, a[1] + 1 AS t, (string_to_array('a,b', ','))[1] AS u, \
         a[b[1]] AS w FROM sb",
    )
    .unwrap();
    let text = |db: &mut Database, sql: &str| -> Vec<Value<'static>> {
        db.query(sql)
            .unwrap()
            .into_iter()
            .map(|r| r[0].clone())
            .collect()
    };
    assert_eq!(
        text(&mut db, "SELECT pg_get_viewdef('vsb')"),
        [Value::text(
            " SELECT a[1] AS p,\n    a[1:2] AS q,\n    (ARRAY[1, 2])[1] AS r,\n    ((a || b))[1] AS s,\n    (a[1] + 1) AS t,\n    (string_to_array('a,b'::text, ','::text))[1] AS u,\n    a[b[1]] AS w\n   FROM sb;"
        )]
    );
    assert_eq!(
        text(&mut db, "SELECT pg_get_viewdef('vsb', true)"),
        [Value::text(
            " SELECT a[1] AS p,\n    a[1:2] AS q,\n    (ARRAY[1, 2])[1] AS r,\n    (a || b)[1] AS s,\n    a[1] + 1 AS t,\n    (string_to_array('a,b'::text, ','::text))[1] AS u,\n    a[b[1]] AS w\n   FROM sb;"
        )]
    );
    assert_eq!(
        text(
            &mut db,
            "SELECT pg_get_constraintdef(oid) FROM pg_constraint \
             WHERE conrelid = 'sb'::regclass ORDER BY conname"
        ),
        [
            Value::text("CHECK ((c <> '{0}'::integer[]))"),
            Value::text("CHECK (((d <> '{x}'::text[]) AND (a[1] > 0)))")
        ]
    );
}
