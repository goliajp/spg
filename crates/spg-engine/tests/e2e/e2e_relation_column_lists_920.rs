//! 9.2.0 — a relation with a column list, `FROM t AS x(a, b)`, as
//! PostgreSQL 18.6 reads it: the list renames the leading columns, the
//! old names are gone, a list longer than the table is 42P10, and a view
//! keeps it as written. SPG refused the list as a syntax error (9.1.0 the
//! same). A derived table's partial list joined by USING kept only the
//! renamed columns, and a simple derived table, `(SELECT * FROM t) q`, is
//! now read through t's indexes.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
create table r1 (x int, y int)	
insert into r1 values (1, 2)	
select * from r1 t(p, q)	1|2
create table r2 (x int, y int)	
insert into r2 values (1, 2)	
select p, t.q from r2 as t(p, q)	1|2
create table r3 (x int, y int)	
insert into r3 values (1, 2)	
select t.x from r3 as t(p, q)	ERROR: 42703: column t.x does not exist
create table r4 (x int, y int)	
insert into r4 values (1, 2)	
select * from r4 t(p) where p = 1 and y = 2	1|2
create table r5 (x int, y int)	
insert into r5 values (1, 2)	
select * from r5 t(a, b, c)	ERROR: 42P10: table "t" has 2 columns available but 3 columns specified
create table r6 (x int, y int)	
insert into r6 values (1, 2)	
select * from r6 t(p, q) join r6 u(r, s) on p = r	1|2|1|2
create table r7 (x int, y int)	
insert into r7 values (1, 2)	
create view v7 as select * from r7 t(p, q)	
select pg_get_viewdef('v7')	 SELECT p,\n    q\n   FROM r7 t(p, q);
select * from v7	1|2
create table r8 (x int, y int)	
insert into r8 values (1, 2)	
create view v8 as select p from r8 t(p) where y > 0	
select pg_get_viewdef('v8')	 SELECT p\n   FROM r8 t(p, y)\n  WHERE (y > 0);
create table r9 (x int, y int)	
insert into r9 values (1, 2)	
select t from r9 t(p, q)	(1,2)
create table r12 (x int, y int)	
insert into r12 values (1, 2)	
select p from r12 t(p, q) for update	1
create table r13 (x int, y int)	
insert into r13 values (1, 2)	
select p from r13 t(p, q) for update of t	1
create table r14 (x int, y int)	
insert into r14 values (1, 2)	
update r14 set y = s.b from r14 s(a, b) where r14.x = s.a returning r14.*	1|2
create table r15 (x int, y int)	
insert into r15 values (1, 2)	
select * from r15 t(k) join r15 u(k) using (k)	1|2|2
create table r16 (x int, y int)	
insert into r16 values (1, 2)	
select * from r16 t(y, x)	1|2
create table r17 (x int, y int)	
insert into r17 values (1, 2)	
select y from r17 t(y, x)	1
with c as (select 1 a, 2 b) select * from c x(m, n)	1|2
select count(*) > 0 from pg_class c(o) where c.relname = 'pg_class'	t
create table r18 (x int, y int)	
insert into r18 values (1, 2)	
select * from only r18 t(p, q)	1|2
create table r19 (x int, y int)	
insert into r19 values (1, 2)	
delete from r19 using r19 s(a) where r19.x = s.a returning s.a	1
create table r20 (x int, y int)	
insert into r20 values (1, 2)	
select * from r20 t(p, q) natural join r20 u(p, q)	1|2
create table s15 (x int, y int)	
insert into s15 values (1, 2)	
select * from (select * from s15) t(k) join (select * from s15) u(k) using (k)	1|2|2
create table s16 (x int, y int)	
insert into s16 values (1, 2)	
select * from (select x, y from s16) t join (select x, y from s16) u using (x)	1|2|2
create table s21 (x int primary key, y int)	
insert into s21 select g, g from generate_series(1, 5) g	
explain (costs off) select * from (select * from s21) t where x = 3	Index Scan using s21_pkey on s21\n  Index Cond: (x = 3)
create table s1 (x int, y int)	
insert into s1 values (1, 2)	
select * from (select * from s1) t(k) join (select * from s1) u(k) on true	1|2|1|2
create table s2 (x int, y int)	
insert into s2 values (1, 2)	
select * from (select x, y from s2) t(k) join (select x, y from s2) u(k) using (k)	1|2|2
create table s3 (x int, y int)	
insert into s3 values (1, 2)	
select * from (select x, y from s3) t(k, a) join (select x, y from s3) u(k, b) using (k)	1|2|2
create table s4 (x int, y int)	
insert into s4 values (1, 2)	
select t.y, u.y from (select x, y from s4) t(k) join (select x, y from s4) u(k) using (k)	2|2
create table s5 (x int, y int)	
insert into s5 values (1, 2)	
select * from (select x, y from s5) t(k) join s5 u on t.k = u.x	1|2|1|2
create table s6 (x int, y int)	
insert into s6 values (1, 2)	
select * from (values (1, 2)) t(k) join (values (1, 3)) u(k) using (k)	1|2|3
create table ts3 (x int, y int)	
insert into ts3 select g, g from generate_series(1, 100) g	
select count(p) from ts3 t(p, q) tablesample bernoulli (100)	100
create table ts4 (x int, y int)	
insert into ts4 select g, g from generate_series(1, 100) g	
select count(*) from ts4 t(p) tablesample bernoulli (0)	0
"#;

fn answer(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => (rows.iter())
            .map(|r| {
                (r.values.iter())
                    .map(|v| match v {
                        spg_storage::Value::Null => String::new(),
                        spg_storage::Value::Bool(b) => String::from(if *b { "t" } else { "f" }),
                        // a value of several lines, as rows are
                        v => spg_engine::eval::value_to_text(v).replace('\n', "\\n"),
                    })
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect::<Vec<_>>()
            .join("\\n"),
        Ok(_) => String::new(),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            let (primary, detail, _) = spg_engine::sqlstate::split_detail_and_hint(&msg);
            let primary = spg_engine::sqlstate::without_table_suffix(&code, primary);
            let detail = detail.and_then(|d| d.lines().next());
            let detail = detail.map_or(String::new(), |d| format!("\\nDETAIL: {d}"));
            format!("ERROR: {code}: {primary}{detail}")
        }
    }
}

#[test]
fn a_column_list_renames_a_relations_columns() {
    let mut e = Engine::new();
    let mut wrong = Vec::new();
    for line in CASES.lines().filter(|l| !l.is_empty()) {
        let (sql, want) = line.split_once('\t').unwrap();
        let got = answer(&mut e, sql);
        if got != want {
            wrong.push(format!("{sql}\n  want {want}\n  got  {got}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Each read takes one index scan, as it does on PostgreSQL 18.6, where
/// the planner pulls the derived table up into the query.
#[test]
fn a_renamed_or_derived_table_is_read_through_its_index() {
    let mut e = Engine::new();
    for sql in [
        "create table ix (x int primary key, y int)",
        "insert into ix select g, g from generate_series(1, 2000) g",
        "analyze ix",
    ] {
        answer(&mut e, sql);
    }
    let scans = |e: &mut Engine| {
        answer(
            e,
            "select idx_scan from pg_stat_user_tables where relname = 'ix'",
        )
    };
    for sql in [
        "select * from ix t(p, q) where p = 3",
        "select q from ix t(p, q) where p = 3",
        "select * from (select * from ix) t where x = 3",
        "select y from (select * from ix) t(p) where p = 3",
    ] {
        let before: u64 = scans(&mut e).parse().unwrap();
        assert_eq!(
            answer(&mut e, sql).split('|').next_back(),
            Some("3"),
            "{sql}"
        );
        let after: u64 = scans(&mut e).parse().unwrap();
        assert_eq!(after, before + 1, "{sql}");
    }
    let plan = answer(
        &mut e,
        "explain (costs off) select q from ix t(p, q) where p = 3",
    );
    assert!(plan.starts_with("Index Scan"), "{plan}");
}
