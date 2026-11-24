//! 9.2.0 — a query in RETURNING reads as of the statement's start, where it
//! read what the statement wrote; the old version of a row the statement
//! replaced is kept in the indexes it reads by. A call or a list a write's
//! clause may not have is refused as PostgreSQL 18.6 does, whose values
//! these are.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_query_in_returning_reads_the_start() {
    let mut e = Engine::new();
    let cases = [
        ("create table j (id int primary key, n int)", ""),
        ("insert into j values (1,10),(2,20)", ""),
        (
            "insert into j values (3, 30) returning (select count(*) from j)",
            "2",
        ),
        (
            "insert into j values (4, 40), (5, 50) returning id, (select max(id) from j), (select count(*) from j b where b.id < j.id)",
            "4|3|3\n5|3|3",
        ),
        (
            "update j set n = n + 1 returning id, (select sum(n) from j)",
            "1|150\n2|150\n3|150\n4|150\n5|150",
        ),
        (
            "delete from j where id = 5 returning (select count(*) from j), exists (select 1 from j b where b.id = j.id)",
            "5|t",
        ),
        (
            "insert into j values (1, 0) on conflict (id) do update set n = 99 returning n, (select n from j where id = 1)",
            "99|11",
        ),
        (
            "with w as (update j set n = 5 where id = 1 returning n, (select n from j where id = 1) o) select * from w",
            "5|99",
        ),
        ("update j set n = 6 where id = 1", ""),
        (
            "update j set n = 7 where id = 1 returning (select n from j where id = 1)",
            "6",
        ),
        (
            "insert into j values (8, 8) returning (select count(*) from j)",
            "4",
        ),
        (
            "delete from j where id = 8 returning (select count(*) from j)",
            "5",
        ),
        ("select count(*) from j", "4"),
        ("select * from j order by id", "1|7\n2|21\n3|31\n4|41"),
        (
            "update j set n = 1 where id = 1 returning array(select n from j order by id), (select id from j b where b.n = j.n limit 1)",
            "{7,21,31,41}|",
        ),
        (
            "update j set n = 1 returning max(n)",
            "ERROR:  42803: aggregate functions are not allowed in RETURNING",
        ),
        (
            "delete from j returning count(*)",
            "ERROR:  42803: aggregate functions are not allowed in RETURNING",
        ),
        (
            "insert into j values (10) returning sum(id)",
            "ERROR:  42803: aggregate functions are not allowed in RETURNING",
        ),
        (
            "insert into j values (10) returning row_number() over ()",
            "ERROR:  42P20: window functions are not allowed in RETURNING",
        ),
        (
            "update j set n = 1 returning n + (select max(x) from (values (1)) v(x))",
            "2\n2\n2\n2",
        ),
        (
            "merge into j using (values (1)) s(k) on id = k when matched then delete returning count(*)",
            "ERROR:  42803: aggregate functions are not allowed in RETURNING",
        ),
        (
            "update j set n = max(n)",
            "ERROR:  42803: aggregate functions are not allowed in UPDATE",
        ),
        (
            "update j set n = rank() over ()",
            "ERROR:  42P20: window functions are not allowed in UPDATE",
        ),
        (
            "update j set n = 1 where max(n) > 1",
            "ERROR:  42803: aggregate functions are not allowed in WHERE",
        ),
        (
            "delete from j where rank() over () = 1",
            "ERROR:  42P20: window functions are not allowed in WHERE",
        ),
        (
            "update j set n = generate_series(1, 2)",
            "ERROR:  0A000: set-returning functions are not allowed in UPDATE",
        ),
        (
            "update j set n = 1 returning generate_series(1, 2)",
            "ERROR:  0A000: set-returning functions are not allowed in RETURNING",
        ),
        (
            "insert into j values (max(1))",
            "ERROR:  42803: aggregate functions are not allowed in VALUES",
        ),
        (
            "insert into j values (rank() over ())",
            "ERROR:  42P20: window functions are not allowed in VALUES",
        ),
        (
            "insert into j values (generate_series(20, 21), 1) returning id",
            "20\n21",
        ),
        (
            "insert into j (id) values (30, 1)",
            "ERROR:  42601: INSERT has more expressions than target columns",
        ),
    ];
    for (sql, want) in cases {
        let got = run(&mut e, sql).replace("unsupported: ", "");
        assert_eq!(got, want, "{sql}");
    }
}

#[test]
fn a_with_query_reads_the_start_by_its_index() {
    let mut e = Engine::new();
    let cases = [
        ("create table j (id int primary key, n int)", ""),
        ("insert into j values (1,10),(2,20)", ""),
        (
            "with w as (update j set n = 11 where id = 1 returning n) select w.n, j.n from w, j where j.id = 1",
            "11|10",
        ),
        (
            "with w as (update j set n = 12 where id = 1 returning n) select (select n from j where id = 1), n from w",
            "11|12",
        ),
        (
            "with w as (insert into j values (1, 5) on conflict (id) do update set n = 13 returning n) select j.n, w.n from w, j where j.id = 1",
            "12|13",
        ),
        (
            "with w as (delete from j where id = 1 returning n) select j.n, w.n from w, j where j.id = 1",
            "13|13",
        ),
        (
            "insert into j values (1, 2, 3)",
            "ERROR:  42601: INSERT has more expressions than target columns",
        ),
        (
            "insert into j values (1, 2), (3, 4, 5)",
            "ERROR:  42601: VALUES lists must all be the same length",
        ),
        (
            "insert into j (id, n) values (1)",
            "ERROR:  42601: INSERT has more target columns than expressions",
        ),
        (
            "insert into j values (1, generate_series(1,2)), (2, 3)",
            "ERROR:  0A000: set-returning functions are not allowed in VALUES",
        ),
        (
            "insert into j values (unnest(array[5,6]), 0) returning *",
            "5|0\n6|0",
        ),
        (
            "insert into j select 1, 2, 3",
            "ERROR:  42601: INSERT has more expressions than target columns",
        ),
        (
            "merge into j using (values (1)) s(k) on max(id) = k when matched then delete",
            "ERROR:  42803: aggregate functions are not allowed in JOIN conditions",
        ),
        (
            "merge into j using (values (1)) s(k) on id = k when matched and count(*) > 1 then delete",
            "ERROR:  42803: aggregate functions are not allowed in MERGE WHEN conditions",
        ),
        (
            "merge into j using (values (1)) s(k) on id = k when not matched then insert values (sum(k), 1)",
            "ERROR:  42803: aggregate functions are not allowed in VALUES",
        ),
        (
            "update j set n = 1 from (values (1)) s(k) where id = k returning max(k)",
            "ERROR:  42803: aggregate functions are not allowed in RETURNING",
        ),
        (
            "update nosuch set n = max(n)",
            "ERROR:  42P01: relation \"nosuch\" does not exist",
        ),
        (
            "insert into j values (77, 1) returning (select max(id) from j), id",
            "6|77",
        ),
    ];
    for (sql, want) in cases {
        let got = run(&mut e, sql).replace("unsupported: ", "");
        assert_eq!(got, want, "{sql}");
    }
}
