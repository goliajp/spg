//! 9.2.0 — `(a, c) IS [NOT] DISTINCT FROM (1, 2)` is read, as PostgreSQL
//! 18.6 reads it, one comparison per pair: any pair distinct, or every
//! pair not; and `(a, c) <> (1, 2)` is any pair unequal, written back as
//! PostgreSQL writes it, `((a <> 1) OR (c <> 2))`. SPG refused the first
//! with a syntax error and wrote the second `(NOT ((a = 1) AND (c = 2)))`.
//! Expected values are PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_row_is_distinct_from_another_pair_by_pair() {
    let mut e = Engine::new();
    for (sql, want) in [
        (r#"create table t (a int, c int)"#, r#""#),
        (
            r#"insert into t values (1, 2), (1, null), (null, null), (3, 4)"#,
            r#""#,
        ),
        (
            r#"select a, c, (a, c) is distinct from (1, 2), (a, c) is not distinct from (1, 2), (a, c) <> (1, 2), (a, c) is distinct from row(1, null) from t order by a nulls last, c nulls last"#,
            r#"1|2|f|t|f|t
1||t|f||f
3|4|t|f|t|t
||t|f||t"#,
        ),
        (
            r#"select count(*) from t where (a, c) is distinct from (null, null)"#,
            r#"3"#,
        ),
        (
            r#"select (1, 2) is distinct from (1, 2, 3)"#,
            r#"ERROR:  42601: unequal number of entries in row expressions"#,
        ),
        (
            r#"create view r3 as select a from t where (a, c) <> (1, 2)"#,
            r#""#,
        ),
        (
            r#"create view r4 as select a from t where (a, c) is distinct from (1, 2)"#,
            r#""#,
        ),
        (
            r#"create view r6 as select a from t where (a, c) is not distinct from row(1, 2)"#,
            r#""#,
        ),
        (
            r#"select pg_get_viewdef('r3')"#,
            r#" SELECT a
   FROM t
  WHERE ((a <> 1) OR (c <> 2));"#,
        ),
        (
            r#"select pg_get_viewdef('r4')"#,
            r#" SELECT a
   FROM t
  WHERE ((a IS DISTINCT FROM 1) OR (c IS DISTINCT FROM 2));"#,
        ),
        (
            r#"select pg_get_viewdef('r6')"#,
            r#" SELECT a
   FROM t
  WHERE (NOT ((a IS DISTINCT FROM 1) OR (c IS DISTINCT FROM 2)));"#,
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
