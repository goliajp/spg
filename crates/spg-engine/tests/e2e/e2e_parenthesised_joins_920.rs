//! 9.2.0 — a parenthesised join in FROM, as PostgreSQL 18.6's deparse
//! writes every view over joins (`FROM ((a1 JOIN b1 ON …) LEFT JOIN c1 ON
//! …)`): nested on the left, nested on the right of an inner or cross join,
//! around a subquery, or aliased as a derived table. SPG refused each with
//! a syntax error, so a dump of such a view did not restore. Expected
//! values are PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_parenthesised_join_is_read() {
    let mut e = Engine::new();
    for (sql, want) in [
        (r#"create table a1 (id int, x int)"#, r#""#),
        (r#"create table b1 (id int, y int)"#, r#""#),
        (r#"create table c1 (id int, z int)"#, r#""#),
        (r#"insert into a1 values (1, 10), (2, 20), (3, 30)"#, r#""#),
        (r#"insert into b1 values (1, 100), (2, 200)"#, r#""#),
        (r#"insert into c1 values (1, 1000), (3, 3000)"#, r#""#),
        (
            r#"select a1.id, y, z from ((a1 join b1 on a1.id = b1.id) left join c1 on c1.id = a1.id) order by 1"#,
            r#"1|100|1000
2|200|"#,
        ),
        (
            r#"select count(*) from (a1 join b1 on a1.id = b1.id)"#,
            r#"2"#,
        ),
        (
            r#"select c1.id, a1.x, b1.y from c1 join (a1 join b1 on a1.id = b1.id) on c1.id = a1.id order by 1"#,
            r#"1|10|100"#,
        ),
        (
            r#"select j.x, j.y from (a1 join b1 on a1.id = b1.id) j order by 1"#,
            r#"10|100
20|200"#,
        ),
        (
            r#"select count(*) FROM ((a1 JOIN b1 ON ((a1.id = b1.id))) LEFT JOIN c1 ON ((c1.id = a1.id)))"#,
            r#"2"#,
        ),
        (
            r#"select count(*) from (((a1 join b1 on a1.id = b1.id)) join c1 on c1.id = b1.id)"#,
            r#"1"#,
        ),
        (
            r#"select count(*) from c1 cross join (a1 cross join b1)"#,
            r#"12"#,
        ),
        (
            r#"select count(*) from ((select 1) s join a1 on true)"#,
            r#"3"#,
        ),
        (r#"select count(*) from ((select 1 q)) s"#, r#"1"#),
        (
            r#"CREATE VIEW v AS SELECT a1.id, a1.x FROM ((a1 JOIN b1 ON ((a1.id = b1.id))) LEFT JOIN c1 ON ((c1.id = a1.id)))"#,
            r#""#,
        ),
        (
            r#"select * from v order by 1"#,
            r#"1|10
2|20"#,
        ),
        (
            r#"select pg_get_viewdef('v')"#,
            r#" SELECT a1.id,
    a1.x
   FROM ((a1
     JOIN b1 ON ((a1.id = b1.id)))
     LEFT JOIN c1 ON ((c1.id = a1.id)));"#,
        ),
        // parentheses around a set operation's or a query's own hold a query
        (
            r#"SELECT count(*) FROM ((VALUES('a'),('a')) INTERSECT (VALUES('a'))) s"#,
            r#"1"#,
        ),
        (
            r#"SELECT count(*) FROM ((select 1) union (select 2)) s"#,
            r#"2"#,
        ),
        (
            r#"SELECT count(*) FROM ((select 1) except (select 2)) s"#,
            r#"1"#,
        ),
        (
            r#"SELECT * FROM ((select 1 x) order by 1 limit 1) s"#,
            r#"1"#,
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
