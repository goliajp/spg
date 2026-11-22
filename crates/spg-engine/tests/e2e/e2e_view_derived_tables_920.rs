//! 9.2.0 — a view's FROM subqueries are laid out as PostgreSQL 18.6's
//! deparse lays them out, `( SELECT a1.x\n           FROM a1 …) s`, eight
//! columns further in, its columns qualified, `LATERAL` only where it was
//! written; and a view over `jsonb_each(…)` alone in FROM reads back. SPG
//! wrote a derived table on one line as `LATERAL (…) AS s`, and stored
//! `FROM jsonb_each(…) e` as `FROM e`, a relation that is not there.
//! Expected values are PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_views_derived_tables_are_laid_out_as_postgresql_does() {
    let mut e = Engine::new();
    for (sql, want) in [
        (r#"create table a1 (id int, x int)"#, r#""#),
        (r#"create table b1 (id int, y int)"#, r#""#),
        (
            r#"create view f1 as select s.x from (select x from a1 where x > 0) s"#,
            r#""#,
        ),
        (
            r#"select pg_get_viewdef('f1')"#,
            r#" SELECT x
   FROM ( SELECT a1.x
           FROM a1
          WHERE (a1.x > 0)) s;"#,
        ),
        (
            r#"create view f2 as select s.x, b1.y from (select id, x from a1) s join b1 on b1.id = s.id"#,
            r#""#,
        ),
        (
            r#"select pg_get_viewdef('f2')"#,
            r#" SELECT s.x,
    b1.y
   FROM (( SELECT a1.id,
            a1.x
           FROM a1) s
     JOIN b1 ON ((b1.id = s.id)));"#,
        ),
        (
            r#"create view f3 as select z.c from a1, lateral (select a1.x + 1 c) z"#,
            r#""#,
        ),
        (
            r#"select pg_get_viewdef('f3')"#,
            r#" SELECT z.c
   FROM a1,
    LATERAL ( SELECT (a1.x + 1) AS c) z;"#,
        ),
        (
            r#"create view f4 as select s.n from (select count(*) n from a1) s(n)"#,
            r#""#,
        ),
        (
            r#"select pg_get_viewdef('f4')"#,
            r#" SELECT n
   FROM ( SELECT count(*) AS n
           FROM a1) s(n);"#,
        ),
        (r#"create table "Mixed" ("Col" int)"#, r#""#),
        (
            r#"create view v3 as select x."Col" from (select "Col" from "Mixed") as "X x" (c), lateral (select 1) as x("Col")"#,
            r#""#,
        ),
        (
            r#"select pg_get_viewdef('v3')"#,
            r#" SELECT x."Col"
   FROM ( SELECT "Mixed"."Col"
           FROM "Mixed") "X x"(c),
    LATERAL ( SELECT 1 AS "?column?") x("Col");"#,
        ),
        (
            r#"create view w4 as select e.key from jsonb_each('{"a":1}') e"#,
            r#""#,
        ),
        (
            r#"create view w6 as select t.k, t.v from jsonb_each_text('{"q":"r"}') as t(k, v)"#,
            r#""#,
        ),
        (r#"select * from w4"#, r#"a"#),
        (r#"select * from w6"#, r#"q|r"#),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
