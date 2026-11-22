//! 9.2.0 — a view's subqueries are laid out as PostgreSQL 18.6's deparse
//! lays them out: each a query of its own, eight columns further in than
//! the query around it, its columns qualified (an enclosing query's too),
//! an output with no name of its own named as PostgreSQL names it, a
//! relation an enclosing query already reads renamed (`a1 a1_1`), and an
//! `EXISTS`, `IN`, `NOT IN` or `ALL` parenthesised as there. SPG wrote each
//! subquery on one line as written. Expected values are PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_views_subqueries_are_laid_out_as_postgresql_does() {
    let mut e = Engine::new();
    for (sql, want) in [
        (r#"create table a1 (id int, x int)"#, r#""#),
        (r#"create table b1 (id int, y int)"#, r#""#),
        (
            r#"create view s1 as select x, (select max(y) from b1 where b1.id = a1.id) m from a1"#,
            r#""#,
        ),
        (
            r#"select pg_get_viewdef('s1')"#,
            r#" SELECT x,
    ( SELECT max(b1.y) AS max
           FROM b1
          WHERE (b1.id = a1.id)) AS m
   FROM a1;"#,
        ),
        (
            r#"create view s2 as select x from a1 where exists (select 1 from b1 where b1.id = a1.id) and x in (select y from b1)"#,
            r#""#,
        ),
        (
            r#"select pg_get_viewdef('s2')"#,
            r#" SELECT x
   FROM a1
  WHERE ((EXISTS ( SELECT 1
           FROM b1
          WHERE (b1.id = a1.id))) AND (x IN ( SELECT b1.y
           FROM b1)));"#,
        ),
        (
            r#"create view s3 as select (select 1) one, (select count(*) from b1) n"#,
            r#""#,
        ),
        (
            r#"select pg_get_viewdef('s3')"#,
            r#" SELECT ( SELECT 1) AS one,
    ( SELECT count(*) AS count
           FROM b1) AS n;"#,
        ),
        (
            r#"create view s4 as select x from a1 where x > (select min(y) from b1 where y > (select min(id) from a1))"#,
            r#""#,
        ),
        (
            r#"select pg_get_viewdef('s4')"#,
            r#" SELECT x
   FROM a1
  WHERE (x > ( SELECT min(b1.y) AS min
           FROM b1
          WHERE (b1.y > ( SELECT min(a1_1.id) AS min
                   FROM a1 a1_1))));"#,
        ),
        (
            r#"select pg_get_viewdef('s1', true)"#,
            r#" SELECT x,
    ( SELECT max(b1.y) AS max
           FROM b1
          WHERE b1.id = a1.id) AS m
   FROM a1;"#,
        ),
        (r#"create table c1 (id int, z int)"#, r#""#),
        (
            r#"create view t1 as select x from a1 where not exists (select 1 from b1 where b1.id = a1.id) and x not in (select y from b1)"#,
            r#""#,
        ),
        (
            r#"select pg_get_viewdef('t1')"#,
            r#" SELECT x
   FROM a1
  WHERE ((NOT (EXISTS ( SELECT 1
           FROM b1
          WHERE (b1.id = a1.id)))) AND (NOT (x IN ( SELECT b1.y
           FROM b1))));"#,
        ),
        (
            r#"select pg_get_viewdef('t1', true)"#,
            r#" SELECT x
   FROM a1
  WHERE NOT (EXISTS ( SELECT 1
           FROM b1
          WHERE b1.id = a1.id)) AND NOT (x IN ( SELECT b1.y
           FROM b1));"#,
        ),
        (
            r#"create view t2 as select (select y from b1 join c1 on b1.id = c1.id where z > 0 order by y limit 1) f from a1"#,
            r#""#,
        ),
        (
            r#"select pg_get_viewdef('t2')"#,
            r#" SELECT ( SELECT b1.y
           FROM (b1
             JOIN c1 ON ((b1.id = c1.id)))
          WHERE (c1.z > 0)
          ORDER BY b1.y
         LIMIT 1) AS f
   FROM a1;"#,
        ),
        (
            r#"create view t3 as select x, (select count(*) from b1 where y = x) n from a1"#,
            r#""#,
        ),
        (
            r#"select pg_get_viewdef('t3')"#,
            r#" SELECT x,
    ( SELECT count(*) AS count
           FROM b1
          WHERE (b1.y = a1.x)) AS n
   FROM a1;"#,
        ),
        (
            r#"create view t4 as select x, (select max(y) + 1 from b1 group by id having count(*) > 1 limit 1) g, (select y as yy from b1 limit 1) h from a1"#,
            r#""#,
        ),
        (
            r#"select pg_get_viewdef('t4')"#,
            r#" SELECT x,
    ( SELECT (max(b1.y) + 1)
           FROM b1
          GROUP BY b1.id
         HAVING (count(*) > 1)
         LIMIT 1) AS g,
    ( SELECT b1.y AS yy
           FROM b1
         LIMIT 1) AS h
   FROM a1;"#,
        ),
        (
            r#"create view t5 as select x from a1 where x = any (select y from b1) or x > all (select id from c1)"#,
            r#""#,
        ),
        (
            r#"select pg_get_viewdef('t5')"#,
            r#" SELECT x
   FROM a1
  WHERE ((x IN ( SELECT b1.y
           FROM b1)) OR (x > ALL ( SELECT c1.id
           FROM c1)));"#,
        ),
        (r#"set search_path = ''"#, r#""#),
        (
            r#"select pg_catalog.pg_get_viewdef('public.s1')"#,
            r#" SELECT x,
    ( SELECT max(b1.y) AS max
           FROM public.b1
          WHERE (b1.id = a1.id)) AS m
   FROM public.a1;"#,
        ),
        (
            r#"select pg_catalog.pg_get_viewdef('public.t3')"#,
            r#" SELECT x,
    ( SELECT count(*) AS count
           FROM public.b1
          WHERE (b1.y = a1.x)) AS n
   FROM public.a1;"#,
        ),
        (r#"reset search_path"#, r#""#),
        (
            r#"create view t6 as select (select y yy from b1 order by yy limit 1) f, (select max(y) from b1) m from a1"#,
            r#""#,
        ),
        (
            r#"select pg_get_viewdef('t6')"#,
            r#" SELECT ( SELECT b1.y AS yy
           FROM b1
          ORDER BY b1.y
         LIMIT 1) AS f,
    ( SELECT max(b1.y) AS max
           FROM b1) AS m
   FROM a1;"#,
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
