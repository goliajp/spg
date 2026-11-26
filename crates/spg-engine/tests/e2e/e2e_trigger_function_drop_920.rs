//! 9.2.0 — a trigger depends on its function, as in PostgreSQL 18.6: DROP
//! FUNCTION refuses while a trigger calls it, naming the trigger, and
//! CASCADE drops the trigger too, as DROP SCHEMA … CASCADE does for a
//! function the schema holds. SPG dropped the function and left the
//! trigger behind, calling nothing.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
create table td (a int)	
create function tdf() returns trigger language plpgsql as $$ begin return new; end $$	
create trigger tdt before insert on td for each row execute function tdf()	
drop function tdf()	ERROR: 2BP01: cannot drop function tdf() because other objects depend on it\nDETAIL: trigger tdt on table td depends on function tdf()
drop function tdf() cascade	
select count(*) from pg_trigger where tgrelid = 'td'::regclass	0
insert into td values (1)	
create schema sd	
create function sd.f2() returns trigger language plpgsql as $$ begin return new; end $$	
create trigger tdt2 after insert on td for each row execute function sd.f2()	
drop schema sd	ERROR: 2BP01: cannot drop schema sd because other objects depend on it\nDETAIL: function sd.f2() depends on schema sd\ntrigger tdt2 on table td depends on function sd.f2()
drop schema sd cascade	
select tgname from pg_trigger where tgrelid = 'td'::regclass	
insert into td values (2)	
select count(*) from td	2
drop table td	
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
fn a_trigger_depends_on_its_function_as_in_postgres() {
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
