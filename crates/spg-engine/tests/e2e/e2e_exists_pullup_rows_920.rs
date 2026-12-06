//! 9.2.0 — a query with an [NOT] EXISTS the planner turns into a join
//! answers as the query it was: `*` named the joined table's columns too,
//! and a subquery over a partitioned table, an inheritance parent or a
//! view read none of its rows, or failed. Expected values are PostgreSQL
//! 18.6's (9.1.0 answered the same as before).

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn exists_reads_the_query_s_own_rows() {
    let mut e = Engine::new();
    let cases = [
        ("create table q (k int, v text)", ""),
        ("insert into q values (1, 'a'), (3, 'c')", ""),
        ("create table s (k int, v text)", ""),
        ("insert into s values (1, 'a'), (2, 'zz'), (3, 'x')", ""),
        ("create table s2 (k int, w int)", ""),
        ("insert into s2 values (1, 10), (2, 20)", ""),
        (
            "select * from s where not exists (select 1 from q where q.k = s.k) order by k",
            "2|zz",
        ),
        (
            "select * from s where exists (select 1 from q where q.k = s.k) order by k",
            "1|a\n3|x",
        ),
        (
            "select * from s where exists (select 1 from q where q.k = s.k and q.v = s.v)",
            "1|a",
        ),
        (
            "select *, 1 from s where exists (select 1 from q where q.k = s.k) order by k",
            "1|a|1\n3|x|1",
        ),
        (
            "select s.*, * from s where exists (select 1 from q where q.k = s.k) order by k",
            "1|a|1|a\n3|x|3|x",
        ),
        (
            "select * from s join s2 using (k) where exists (select 1 from q where q.k = s.k)",
            "1|a|10",
        ),
        (
            "select * from s natural join s2 where not exists (select 1 from q where q.k = s.k)",
            "2|zz|20",
        ),
        (
            "select * from s, s2 where s.k = s2.k and exists (select 1 from q where q.k = s.k)",
            "1|a|1|10",
        ),
        (
            "select * from s x where not exists (select 1 from q where q.k = x.k) and exists (select 1 from s2 where s2.k = x.k)",
            "2|zz",
        ),
        (
            "select * from s where exists (select 1 from q where q.k = s.k) limit 1",
            "1|a",
        ),
        (
            "select count(*) from s where not exists (select 1 from q where q.k = s.k)",
            "1",
        ),
        (
            "select * from (select * from s) d where exists (select 1 from q where q.k = d.k) order by k",
            "1|a\n3|x",
        ),
        ("create table p (k int, v text) partition by list (k)", ""),
        ("create table p1 partition of p for values in (1, 3)", ""),
        ("insert into p values (1, 'a'), (3, 'c')", ""),
        (
            "select * from s where exists (select 1 from p where p.k = s.k) order by k",
            "1|a\n3|x",
        ),
        (
            "select * from s where not exists (select 1 from p where p.k = s.k) order by k",
            "2|zz",
        ),
        ("create table h (k int, v text)", ""),
        ("create table h1 () inherits (h)", ""),
        ("insert into h1 values (3, 'c')", ""),
        (
            "select * from s where exists (select 1 from h where h.k = s.k)",
            "3|x",
        ),
        (
            "select * from s where not exists (select 1 from only h where h.k = s.k) order by k",
            "1|a\n2|zz\n3|x",
        ),
        ("create view qv as select * from q where k > 1", ""),
        (
            "select * from s where exists (select 1 from qv where qv.k = s.k)",
            "3|x",
        ),
        (
            "select * from s where not exists (select 1 from qv where qv.k = s.k) order by k",
            "1|a\n2|zz",
        ),
        (
            "with c as (select 3 as k) select * from s where exists (select 1 from c where c.k = s.k)",
            "3|x",
        ),
    ];
    for (sql, want) in cases {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}

#[test]
fn correlated_exists_respects_its_own_row_counts() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE limits (id int, n int)",
        "INSERT INTO limits VALUES (1, 0), (2, 1), (3, NULL)",
        "CREATE TABLE matches (id int)",
        "INSERT INTO matches VALUES (1), (2), (2), (3)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    let cases = [
        (
            "SELECT count(*) FROM limits a WHERE EXISTS \
             (SELECT 1 FROM matches b WHERE b.id = a.id LIMIT 0)",
            "0",
        ),
        (
            "SELECT a.id FROM limits a WHERE EXISTS \
             (SELECT 1 FROM matches b WHERE b.id = a.id OFFSET 1) ORDER BY a.id",
            "2",
        ),
        (
            "SELECT a.id FROM limits a WHERE EXISTS \
             (SELECT 1 FROM matches b WHERE b.id = a.id LIMIT a.n) ORDER BY a.id",
            "2\n3",
        ),
        (
            "SELECT count(*) FROM limits a WHERE EXISTS \
             (SELECT 1 FROM matches b WHERE b.id = a.id LIMIT (SELECT 0))",
            "0",
        ),
        (
            "SELECT count(*) FROM limits a WHERE NOT EXISTS \
             (SELECT 1 FROM matches b WHERE b.id = a.id OFFSET a.n)",
            "0",
        ),
    ];
    assert_eq!(
        cases.map(|(sql, _)| run(&mut e, sql)),
        cases.map(|(_, want)| want)
    );
}
