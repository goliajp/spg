//! 9.2.0 — a row constructor's `t.*` entry is every column of `t`, as in
//! PostgreSQL 18.6: `ROW(u.*, 1)` over `u (a, b)` has three fields, and
//! `ROW(u.*) IS NULL` is true for a row of NULLs. SPG read the entry as
//! the whole row, one field (`("(,)",1)`; `ROW(u.*) IS NULL` false for
//! it), and refused `ROW(u.*)` alone as `function row(u) does not exist`.
//! A view stores the entry expanded and writes the constructor `ROW(...)`
//! (it wrote `"row"(...)`). Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_row_constructors_star_is_every_column() {
    let mut e = Engine::new();
    for (sql, want) in [
        (r#"CREATE TABLE u (a int, b text)"#, r#""#),
        (r#"INSERT INTO u VALUES (NULL, NULL), (1, 'x')"#, r#""#),
        (
            r#"SELECT row(u.*, 1) FROM u ORDER BY a NULLS FIRST"#,
            r#"(,,1)
(1,x,1)"#,
        ),
        (
            r#"SELECT row(u.*) IS NULL, row(u.*) IS NOT NULL FROM u ORDER BY a NULLS FIRST"#,
            r#"t|f
f|t"#,
        ),
        (
            r#"SELECT (u.*, 2) FROM u ORDER BY a NULLS FIRST"#,
            r#"(,,2)
(1,x,2)"#,
        ),
        (
            r#"SELECT row(u.*) = row(1, 'x') FROM u ORDER BY a NULLS FIRST"#,
            r#"
t"#,
        ),
        (
            r#"SELECT row(u.*, u.*), pg_typeof(row(u.*)), row(1, u.*) FROM u WHERE a = 1"#,
            r#"(1,x,1,x)|record|(1,1,x)"#,
        ),
        (
            r#"SELECT row(u.*)::text, row(u), coalesce(row(u.*)), array[row(u.*)] FROM u WHERE a = 1"#,
            r#"(1,x)|("(1,x)")|(1,x)|{"(1,x)"}"#,
        ),
        (
            r#"SELECT (SELECT row(v.*) FROM (SELECT 1 p, 2 q) v), (SELECT count(*) FROM u w WHERE row(w.*) = row(u.a, u.b)) FROM u ORDER BY a NULLS FIRST"#,
            r#"(1,2)|0
(1,2)|1"#,
        ),
        (r#"SELECT row(x.*) FROM (SELECT 1 a, 'q' b) x"#, r#"(1,q)"#),
        (
            r#"SELECT row(c.*) FROM (VALUES (1, 'z')) c(m, n)"#,
            r#"(1,z)"#,
        ),
        (
            r#"WITH w AS (SELECT 1 i, 2 j) SELECT row(w.*) FROM w"#,
            r#"(1,2)"#,
        ),
        // the statement's own FROM is looked in first, then the outer one
        (
            r#"SELECT (SELECT row(u.*) FROM (SELECT 1) z) FROM u WHERE a = 1"#,
            r#"(1,x)"#,
        ),
        (
            r#"CREATE VIEW rv2 AS SELECT a FROM u WHERE row(u.*) IS NOT NULL"#,
            r#""#,
        ),
        (
            r#"SELECT pg_get_viewdef('rv2')"#,
            r#" SELECT a
   FROM u
  WHERE (ROW(a, b) IS NOT NULL);"#,
        ),
        (
            r#"UPDATE u SET b = 'y' WHERE row(u.*) = row(1, 'x')"#,
            r#""#,
        ),
        (r#"DELETE FROM u WHERE row(u.*) IS NULL"#, r#""#),
        (r#"SELECT concat_ws('|', a, b) FROM u"#, r#"1|y"#),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
