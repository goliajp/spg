//! 9.2.0 — a view over more than one relation names each column with the
//! relation it is of (`a1.x`, `b1.y`, a merged `USING` column its left
//! relation's), its pretty form drops the parentheses around the joins and
//! their ON, `XMLPARSE`'s text is typed, and a cast to `bit varying(3)` is
//! spelled so, as PostgreSQL 18.6's deparse writes them. SPG wrote bare
//! columns, `(a1 JOIN b1 ON (…))` in the pretty form, `varbit(3)` and the
//! internal `'101'::__bit_literal`. An ORDER BY or GROUP BY entry naming
//! an output is written as that output's expression. Expected values are
//! PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_view_over_several_relations_is_laid_out_as_postgresql_does() {
    let mut e = Engine::new();
    for (sql, want) in [
        (r#"create table a1 (id int, x int)"#, ""),
        (r#"create table b1 (id int, y int)"#, ""),
        (r#"create table c1 (id int, z int)"#, ""),
        (r#"create table xt (s text, v varchar)"#, ""),
        (
            r#"create view v1 as select a1.id, x, y, z from a1 join b1 on a1.id = b1.id and b1.y > 0 left join c1 on c1.id = a1.id where x > 0 or y < 3 order by y"#,
            "",
        ),
        (
            r#"create view v2 as select a1.id from a1, b1 join c1 on b1.id = c1.id where a1.id = b1.id"#,
            "",
        ),
        (
            r#"create view v3 as select id, x, y, x + y s from a1 left join b1 using (id) order by s"#,
            "",
        ),
        (
            r#"create view v4 as select q.x, y from a1 q, b1 where q.id = b1.id group by q.x, y having count(*) > 1"#,
            "",
        ),
        (
            r#"create view v5 as select xmlparse(content s) a, xmlparse(document v) b, xmlparse(content 'x' preserve whitespace) c, b'101'::bit varying(3) d from xt"#,
            "",
        ),
        (
            r#"select pg_get_viewdef('v1', true)"#,
            r#" SELECT a1.id,
    a1.x,
    b1.y,
    c1.z
   FROM a1
     JOIN b1 ON a1.id = b1.id AND b1.y > 0
     LEFT JOIN c1 ON c1.id = a1.id
  WHERE a1.x > 0 OR b1.y < 3
  ORDER BY b1.y;"#,
        ),
        (
            r#"select pg_get_viewdef('v1')"#,
            r#" SELECT a1.id,
    a1.x,
    b1.y,
    c1.z
   FROM ((a1
     JOIN b1 ON (((a1.id = b1.id) AND (b1.y > 0))))
     LEFT JOIN c1 ON ((c1.id = a1.id)))
  WHERE ((a1.x > 0) OR (b1.y < 3))
  ORDER BY b1.y;"#,
        ),
        (
            r#"select pg_get_viewdef('v2', true)"#,
            r#" SELECT a1.id
   FROM a1,
    b1
     JOIN c1 ON b1.id = c1.id
  WHERE a1.id = b1.id;"#,
        ),
        (
            r#"select pg_get_viewdef('v2')"#,
            r#" SELECT a1.id
   FROM a1,
    (b1
     JOIN c1 ON ((b1.id = c1.id)))
  WHERE (a1.id = b1.id);"#,
        ),
        (
            r#"select pg_get_viewdef('v3', true)"#,
            r#" SELECT a1.id,
    a1.x,
    b1.y,
    a1.x + b1.y AS s
   FROM a1
     LEFT JOIN b1 USING (id)
  ORDER BY (a1.x + b1.y);"#,
        ),
        (
            r#"select pg_get_viewdef('v3')"#,
            r#" SELECT a1.id,
    a1.x,
    b1.y,
    (a1.x + b1.y) AS s
   FROM (a1
     LEFT JOIN b1 USING (id))
  ORDER BY (a1.x + b1.y);"#,
        ),
        (
            r#"select pg_get_viewdef('v4')"#,
            r#" SELECT q.x,
    b1.y
   FROM a1 q,
    b1
  WHERE (q.id = b1.id)
  GROUP BY q.x, b1.y
 HAVING (count(*) > 1);"#,
        ),
        (
            r#"select pg_get_viewdef('v5')"#,
            r#" SELECT XMLPARSE(CONTENT s STRIP WHITESPACE) AS a,
    XMLPARSE(DOCUMENT (v)::text STRIP WHITESPACE) AS b,
    XMLPARSE(CONTENT 'x'::text PRESERVE WHITESPACE) AS c,
    ('101'::"bit")::bit varying(3) AS d
   FROM xt;"#,
        ),
        // an ORDER BY or GROUP BY entry naming an output is that output
        (
            r#"create view w1 as select x + 1 s, x from a1 order by s, x"#,
            "",
        ),
        (
            r#"select pg_get_viewdef('w1')"#,
            r#" SELECT (x + 1) AS s,
    x
   FROM a1
  ORDER BY (x + 1), x;"#,
        ),
        (r#"create view w2 as select x k from a1 order by k"#, ""),
        (
            r#"select pg_get_viewdef('w2')"#,
            r#" SELECT x AS k
   FROM a1
  ORDER BY x;"#,
        ),
        // a GROUP BY name that is a column is the column
        (
            r#"create view w4 as select x + 1 as x from a1 group by x"#,
            "",
        ),
        (
            r#"select pg_get_viewdef('w4')"#,
            r#" SELECT (x + 1) AS x
   FROM a1
  GROUP BY x;"#,
        ),
        (r#"create view w3 as select x + 1 s from a1 group by s"#, ""),
        (
            r#"select pg_get_viewdef('w3')"#,
            r#" SELECT (x + 1) AS s
   FROM a1
  GROUP BY (x + 1);"#,
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
