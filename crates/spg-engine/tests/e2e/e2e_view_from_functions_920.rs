//! 9.2.0 — a function in a view's FROM is written as PostgreSQL 18.6's
//! deparse writes it: the call with its constant typed, `WITH ORDINALITY`
//! where written, its alias naming every column (`generate_series(1, 3)
//! g(g)`, `jsonb_each(…) e(key, value)`), `LATERAL` where it reads an
//! earlier item, a `*` over it expanded, and a LATERAL subquery written so
//! kept one. SPG wrote the stored body on one line, the parser's wrapper
//! around a correlated call nested twice. Expected values are PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_function_in_a_views_from_is_written_as_postgresql_does() {
    let mut e = Engine::new();
    for (sql, want) in [
        (r#"create table a1 (id int, x int, j jsonb)"#, r#""#),
        (
            r#"create view g1 as select g from generate_series(1, 3) g"#,
            r#""#,
        ),
        (
            r#"create view g2 as select e from a1, generate_series(1, a1.x) e"#,
            r#""#,
        ),
        (
            r#"create view g3 as select u from a1, unnest(array[a1.x]) u"#,
            r#""#,
        ),
        (
            r#"create view g4 as select e.key from jsonb_each('{"a":1}') e"#,
            r#""#,
        ),
        (
            r#"create view g5 as select k from generate_series(1, 2) with ordinality as t(k, n)"#,
            r#""#,
        ),
        (
            r#"create view g6 as select * from unnest(array[1,2]) u"#,
            r#""#,
        ),
        (
            r#"create view g7 as select n from generate_series(1, 3) n where n > 1"#,
            r#""#,
        ),
        (
            r#"select pg_get_viewdef('g1')"#,
            r#" SELECT g
   FROM generate_series(1, 3) g(g);"#,
        ),
        (
            r#"select pg_get_viewdef('g2')"#,
            r#" SELECT e.e
   FROM a1,
    LATERAL generate_series(1, a1.x) e(e);"#,
        ),
        (
            r#"select pg_get_viewdef('g3')"#,
            r#" SELECT u.u
   FROM a1,
    LATERAL unnest(ARRAY[a1.x]) u(u);"#,
        ),
        (
            r#"select pg_get_viewdef('g4')"#,
            r#" SELECT key
   FROM jsonb_each('{"a": 1}'::jsonb) e(key, value);"#,
        ),
        (
            r#"select pg_get_viewdef('g5')"#,
            r#" SELECT k
   FROM generate_series(1, 2) WITH ORDINALITY t(k, n);"#,
        ),
        (
            r#"select pg_get_viewdef('g6')"#,
            r#" SELECT u
   FROM unnest(ARRAY[1, 2]) u(u);"#,
        ),
        (
            r#"select pg_get_viewdef('g7')"#,
            r#" SELECT n
   FROM generate_series(1, 3) n(n)
  WHERE (n > 1);"#,
        ),
        (
            r#"insert into a1 values (1, 2, '{"k": 1, "m": "z"}')"#,
            r#""#,
        ),
        (
            r#"create view jw1 as select e.key from a1, lateral (select * from jsonb_each(a1.j) as e) e"#,
            r#""#,
        ),
        (
            r#"create view jw2 as select e.key, e.value from a1 cross join jsonb_each(a1.j) e"#,
            r#""#,
        ),
        (
            r#"create view jw3 as select e from a1, generate_series(1, a1.x) e"#,
            r#""#,
        ),
        (
            r#"create view jw4 as select e.key from jsonb_each('{"a":1}') e"#,
            r#""#,
        ),
        (
            r#"create view jw5 as select u from a1, unnest(array[a1.x]) u"#,
            r#""#,
        ),
        (
            r#"create view jw6 as select t.k, t.v from jsonb_each_text('{"q":"r"}') as t(k, v)"#,
            r#""#,
        ),
        (
            r#"select pg_get_viewdef('jw1')"#,
            r#" SELECT e.key
   FROM a1,
    LATERAL ( SELECT e_1.key,
            e_1.value
           FROM jsonb_each(a1.j) e_1(key, value)) e;"#,
        ),
        (
            r#"select pg_get_viewdef('jw2')"#,
            r#" SELECT e.key,
    e.value
   FROM (a1
     CROSS JOIN LATERAL jsonb_each(a1.j) e(key, value));"#,
        ),
        (
            r#"select pg_get_viewdef('jw3')"#,
            r#" SELECT e.e
   FROM a1,
    LATERAL generate_series(1, a1.x) e(e);"#,
        ),
        (
            r#"select pg_get_viewdef('jw4')"#,
            r#" SELECT key
   FROM jsonb_each('{"a": 1}'::jsonb) e(key, value);"#,
        ),
        (
            r#"select pg_get_viewdef('jw5')"#,
            r#" SELECT u.u
   FROM a1,
    LATERAL unnest(ARRAY[a1.x]) u(u);"#,
        ),
        (
            r#"select pg_get_viewdef('jw6')"#,
            r#" SELECT k,
    v
   FROM jsonb_each_text('{"q": "r"}'::jsonb) t(k, v);"#,
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
