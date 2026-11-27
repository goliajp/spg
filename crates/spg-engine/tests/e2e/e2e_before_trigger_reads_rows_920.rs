//! 9.2.0 — a BEFORE row trigger whose body writes, and reads the table its
//! statement writes inside that write (`insert into log values ((select
//! count(*) from t))`), sees each row the statement wrote before the firing
//! row, as PostgreSQL 18.6 shows it: the write waits for the statement's
//! rows, and its reads of the table are answered as the trigger fires. SPG
//! answered them after every row's trigger had run, from the table as it
//! stood before the statement (9.1.0 the same).

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
create table p1 (id int primary key, v int)	
create table l1 (m text)	
create function f1() returns trigger language plpgsql as $$ begin insert into l1 values ('b' || new.id || ':' || (select count(*) from p1)); return new; end $$	
create trigger g1 before insert on p1 for each row execute function f1()	
insert into p1 values (1, 1), (2, 2)	
select * from l1 order by 1	b1:0\nb2:1
create table p2 (id int primary key, v int)	
create table l2 (m text)	
create function f2() returns trigger language plpgsql as $$ begin insert into l2 values ('b' || new.id || ':' || (select count(*) from p2)); return new; end $$	
create trigger g2 before insert on p2 for each row execute function f2()	
insert into p2 select g, g from generate_series(1, 3) g	
select * from l2 order by 1	b1:0\nb2:1\nb3:2
create table p4 (id int primary key, v int)	
create table l4 (m text)	
insert into p4 values (1, 0), (2, 0)	
create function f4() returns trigger language plpgsql as $$ begin insert into l4 values ('u' || new.id || ':' || (select sum(v) from p4)); return new; end $$	
create trigger g4 before update on p4 for each row execute function f4()	
update p4 set v = 5	
select * from l4 order by 1	u1:0\nu2:5
create table t1 (id int primary key, v int)	
create table lg1 (m text)	
insert into t1 values (1, 0)	
create function bu_1() returns trigger language plpgsql as $$ begin insert into lg1 values ('u' || new.id || ':' || (select count(*) from t1)); return new; end $$	
create trigger tu_1 before update on t1 for each row execute function bu_1()	
insert into t1 values (1, 1), (2, 2) on conflict (id) do update set v = excluded.v	
select * from lg1 order by 1	u1:1
select * from t1 order by 1	1|1\n2|2
create table t2 (id int, v int)	
create table lg2 (m text)	
create function b1_2() returns trigger language plpgsql as $$ begin insert into lg2 values ('one'); return new; end $$	
create function b2_2() returns trigger language plpgsql as $$ begin insert into lg2 values ('two saw ' || (select count(*) from lg2)); return new; end $$	
create trigger a1_2 before insert on t2 for each row execute function b1_2()	
create trigger a2_2 before insert on t2 for each row execute function b2_2()	
insert into t2 values (1, 1)	
select * from lg2 order by 1	one\ntwo saw 1
create table t3 (id int, v int)	
create table lg3 (m text)	
create function b3_3() returns trigger language plpgsql as $$ begin insert into lg3 values ('x'); insert into lg3 values ('saw ' || (select count(*) from lg3)); return new; end $$	
create trigger a3_3 before insert on t3 for each row execute function b3_3()	
insert into t3 values (1, 1), (2, 2)	
select * from lg3 order by 1	saw 1\nsaw 3\nx\nx
create table q1 (id int primary key, v int)	
create table m1 (m text)	
create function h1() returns trigger language plpgsql as $$ declare n int; begin select count(*) into n from q1; insert into m1 values ('b' || new.id || ':' || n); return new; end $$	
create trigger k1 before insert on q1 for each row execute function h1()	
insert into q1 values (1, 1), (2, 2)	
select * from m1 order by 1	b1:0\nb2:1
create table q2 (id int primary key, v int)	
create function h2() returns trigger language plpgsql as $$ begin new.v := (select count(*) from q2); return new; end $$	
create trigger k2 before insert on q2 for each row execute function h2()	
insert into q2 values (1, 0), (2, 0), (3, 0)	
select * from q2 order by 1	1|0\n2|1\n3|2
create table q3 (id int primary key, v int)	
create function h3() returns trigger language plpgsql as $$ begin raise notice 'n=%', (select count(*) from q3); return new; end $$	
create trigger k3 before insert on q3 for each row execute function h3()	
insert into q3 values (1, 0), (2, 0)	
select count(*) from q3	2
create table r1 (id int primary key, v int)	
create table n1 (m text)	
create function e1() returns trigger language plpgsql as $$ begin insert into n1 values (new.id || ':' || exists (select 1 from r1 where id < new.id)); return new; end $$	
create trigger y1 before insert on r1 for each row execute function e1()	
insert into r1 values (1, 1), (2, 2)	
select * from n1 order by 1	1:false\n2:true
create table r2 (id int primary key, v int)	
create table n2 (m text)	
create function e2() returns trigger language plpgsql as $$ begin insert into n2 values (new.id || ':' || (new.id - 1 in (select id from r2))); return new; end $$	
create trigger y2 before insert on r2 for each row execute function e2()	
insert into r2 values (1, 1), (2, 2), (4, 4)	
select * from n2 order by 1	1:false\n2:true\n4:false
create table r3 (id int primary key, v int)	
create table n3 (m text)	
create function e3() returns trigger language plpgsql as $$ begin insert into n3 select new.id || ':' || count(*) from r3; return new; end $$	
create trigger y3 before insert on r3 for each row execute function e3()	
insert into r3 values (1, 1), (2, 2), (3, 3)	
select * from n3 order by 1	1:0\n2:1\n3:2
create table r4 (id int primary key, v int)	
create table n4 (m text, k int)	
insert into n4 values ('a', 0), ('b', 1), ('c', 2)	
create function e4() returns trigger language plpgsql as $$ begin update n4 set m = m || '+' where k = (select count(*) from r4); return new; end $$	
create trigger y4 before insert on r4 for each row execute function e4()	
insert into r4 values (1, 1), (2, 2)	
select * from n4 order by 2	a+|0\nb+|1\nc|2
create table r5 (id int primary key, v int)	
create table n5 (k int)	
insert into n5 values (0), (1), (2)	
create function e5() returns trigger language plpgsql as $$ begin delete from n5 where k = (select count(*) from r5); return new; end $$	
create trigger y5 before insert on r5 for each row execute function e5()	
insert into r5 values (1, 1), (2, 2)	
select * from n5 order by 1	2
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
fn a_before_triggers_write_reads_the_rows_before_it() {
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
