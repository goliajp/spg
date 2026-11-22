//! 9.2.0 — a LATERAL subquery over a function in FROM names its columns as
//! PostgreSQL 18.6 does: `LATERAL (SELECT * FROM generate_series(1, a1.x)
//! AS e) e` has a column `e`, so `SELECT e` reads it rather than the whole
//! row, and one over `jsonb_each(a1.j)` has `key` and `value`. SPG named
//! the first `col0`, answering `(1)` for 1, and refused `e.key`; views over
//! such FROM items read the same. Expected values are PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_lateral_subquery_over_a_function_names_its_columns() {
    let mut e = Engine::new();
    for (sql, want) in [
        (r#"create table a1 (id int, x int, j jsonb)"#, r#""#),
        (
            r#"insert into a1 values (1, 2, '{"k": 1, "m": "z"}')"#,
            r#""#,
        ),
        (
            r#"select e.key from a1, lateral (select * from jsonb_each(a1.j) as e) e order by 1"#,
            r#"k
m"#,
        ),
        (
            r#"select e from a1, generate_series(1, a1.x) e order by 1"#,
            r#"1
2"#,
        ),
        (
            r#"select e from a1, lateral (select * from generate_series(1, a1.x) as e) e order by 1"#,
            r#"1
2"#,
        ),
        (
            r#"select e from a1, lateral (select * from lateral (select * from generate_series(1, a1.x) as e) as e) as e order by 1"#,
            r#"1
2"#,
        ),
        (
            r#"select e.key from a1 cross join lateral (select * from jsonb_each(a1.j) as e) as e order by 1"#,
            r#"k
m"#,
        ),
        (
            r#"create view w1 as select e.key from a1, lateral (select * from jsonb_each(a1.j) as e) e"#,
            r#""#,
        ),
        (
            r#"create view w2 as select e.key, e.value from a1 cross join jsonb_each(a1.j) e"#,
            r#""#,
        ),
        (
            r#"create view w3 as select e from a1, generate_series(1, a1.x) e"#,
            r#""#,
        ),
        (
            r#"create view w4 as select e.key from jsonb_each('{"a":1}') e"#,
            r#""#,
        ),
        (
            r#"create view w5 as select u from a1, unnest(array[a1.x]) u"#,
            r#""#,
        ),
        (
            r#"create view w6 as select t.k, t.v from jsonb_each_text('{"q":"r"}') as t(k, v)"#,
            r#""#,
        ),
        (
            r#"select * from w1 order by 1"#,
            r#"k
m"#,
        ),
        (
            r#"select * from w2 order by 1"#,
            r#"k|1
m|"z""#,
        ),
        (
            r#"select * from w3 order by 1"#,
            r#"1
2"#,
        ),
        (r#"select * from w4"#, r#"a"#),
        (r#"select * from w5"#, r#"2"#),
        (r#"select * from w6"#, r#"q|r"#),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
