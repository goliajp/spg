//! 9.2.0 — an AFTER row trigger runs once its statement is done and its
//! writes take effect as it runs, as in PostgreSQL 18.6: the query after a
//! write sees it, a later trigger sees an earlier one's, an EXCEPTION block
//! takes its writes back, and an error takes back the statement and every
//! trigger's writes. SPG queued a trigger's writes behind it; MERGE's AFTER
//! row triggers, and those a foreign key's ON DELETE action fires in a child
//! table, kept doing so after the other statements' ran live.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
drop table if exists la, lb, ll	
drop function if exists la_a, la_b, la_c	
create table la (id int primary key, v int)	
create table lb (n bigint, note text)	
create table ll (seq serial, what text, n bigint)	
create function la_a() returns trigger language plpgsql as $$ begin insert into lb values (new.id, 'a'); return null; end $$	
create function la_b() returns trigger language plpgsql as $$ declare c bigint; begin select count(*) into c from lb; insert into ll (what, n) values ('b sees lb', c); return null; end $$	
create function la_c() returns trigger language plpgsql as $$ begin begin insert into lb values (-1, 'c'); if new.v < 0 then raise exception 'neg'; end if; exception when others then insert into ll (what, n) values ('c caught', new.id); end; return null; end $$	
create trigger t1 after insert on la for each row execute function la_a()	
create trigger t2 after insert on la for each row execute function la_b()	
create trigger t3 after insert on la for each row execute function la_c()	
insert into la values (1, 1), (2, -2), (3, 3)	
select seq, what, n from ll order by seq	1|b sees lb|1\n2|b sees lb|3\n3|c caught|2\n4|b sees lb|4
select n, note from lb order by n, note	-1|c\n-1|c\n1|a\n2|a\n3|a
create function la_d() returns trigger language plpgsql as $$ begin insert into lb values (new.id * 100, 'd'); if new.id = 5 then raise exception 'boom %', new.id; end if; return null; end $$	
create trigger t4 after insert on la for each row execute function la_d()	
insert into la values (4, 4), (5, 5)	ERROR: P0001: boom 5
select count(*) from la where id in (4, 5)	0
select count(*) from lb where n >= 400	0
update la set v = v + 1 where id = 1	
create function la_e() returns trigger language plpgsql as $$ declare c bigint; begin update lb set note = note || '!' where n = old.id; select count(*) into c from lb where note like '%!'; insert into ll (what, n) values ('e ' || tg_op, c); return null; end $$	
create trigger t5 after update or delete on la for each row execute function la_e()	
update la set v = 10 where id = 3	
delete from la where id = 1	
select n, note from lb order by n, note	-1|c\n-1|c\n1|a!\n2|a\n3|a!
select seq, what, n from ll order by seq	1|b sees lb|1\n2|b sees lb|3\n3|c caught|2\n4|b sees lb|4\n7|e UPDATE|1\n8|e DELETE|2
drop table la, lb, ll	
drop function la_a, la_b, la_c, la_d, la_e	
drop table if exists ka, kb	
drop function if exists ka_a	
create table ka (id int)	
create table kb (id int primary key)	
insert into kb values (7)	
create function ka_a() returns trigger language plpgsql as $$ begin insert into kb values (new.id); return null; end $$	
create trigger k1 after insert on ka for each row execute function ka_a()	
insert into ka values (6), (7)	ERROR: 23505: duplicate key value violates unique constraint "kb_pkey"\nDETAIL: Key (id)=(7) already exists.
select count(*) from ka	0
select id from kb order by id	7
begin	
insert into ka values (8)	
select id from kb order by id	7\n8
rollback	
select id from kb order by id	7
select count(*) from ka	0
drop table ka, kb	
drop function ka_a	
drop table if exists ma, mb, ml	
create table ma (id int primary key, v int)	
create table mb (n bigint, note text)	
create table ml (seq serial, what text, n bigint)	
insert into ma values (1, 1), (2, 2)	
create function ma_a() returns trigger language plpgsql as $$ declare c bigint; begin insert into mb values (coalesce(new.id, old.id), tg_op); select count(*) into c from mb; insert into ml (what, n) values (tg_op || ' ' || coalesce(new.id, old.id), c); return null; end $$	
create function ma_b() returns trigger language plpgsql as $$ declare c bigint; begin select count(*) into c from mb; insert into ml (what, n) values ('b sees mb', c); return null; end $$	
create trigger m1 after insert or update or delete on ma for each row execute function ma_a()	
create trigger m2 after insert on ma for each row execute function ma_b()	
merge into ma using (values (1, 10), (3, 3), (2, 0), (4, 4)) s(id, v) on ma.id = s.id when matched and s.v = 0 then delete when matched then update set v = s.v when not matched then insert values (s.id, s.v)	
select seq, what, n from ml order by seq	1|UPDATE 1|1\n2|INSERT 3|2\n3|b sees mb|2\n4|DELETE 2|3\n5|INSERT 4|4\n6|b sees mb|4
select n, note from mb order by n, note	1|UPDATE\n2|DELETE\n3|INSERT\n4|INSERT
select id, v from ma order by id	1|10\n3|3\n4|4
drop table ma, mb, ml	
drop function ma_a, ma_b	
drop table if exists kc, kn, kp, kw, kl	
create table kp (id int primary key)	
create table kn (id int primary key, p int references kp(id) on delete set null)	
create table kc (id int primary key, p int references kp(id) on delete cascade)	
create table kw (n int)	
create table kl (seq serial, what text, n bigint)	
insert into kp values (1), (2)	
insert into kc values (10, 1), (11, 1), (12, 2)	
insert into kn values (20, 1)	
create function kc_a() returns trigger language plpgsql as $$ declare c bigint; begin insert into kw values (old.id); select count(*) into c from kw; insert into kl (what, n) values (tg_table_name || ' ' || tg_op || ' ' || old.id, c); return null; end $$	
create trigger c1 after delete on kc for each row execute function kc_a()	
create trigger n1 after update on kn for each row execute function kc_a()	
delete from kp where id = 1	
select seq, what, n from kl order by seq	1|kn UPDATE 20|1\n2|kc DELETE 10|2\n3|kc DELETE 11|3
merge into kp using (values (2)) s(id) on kp.id = s.id when matched then delete	
select seq, what, n from kl order by seq	1|kn UPDATE 20|1\n2|kc DELETE 10|2\n3|kc DELETE 11|3\n4|kc DELETE 12|4
select id, p from kn order by id	20|
select count(*) from kc	0
drop table kc, kn, kp, kw, kl	
drop function kc_a	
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
            // a DETAIL of several lines, without the CONTEXT that may follow it
            let detail = detail.and_then(|d| d.split("\nCONTEXT:").next());
            let detail = detail.map_or(String::new(), |d| {
                format!("\\nDETAIL: {}", d.replace('\n', "\\n"))
            });
            format!("ERROR: {code}: {primary}{detail}")
        }
    }
}

#[test]
fn an_after_trigger_writes_as_it_runs_as_in_postgres() {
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
