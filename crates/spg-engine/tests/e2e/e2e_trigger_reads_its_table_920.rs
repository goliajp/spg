//! 9.2.0 — a trigger's query of the table its statement writes, answered
//! as PostgreSQL 18.6 answers it: a BEFORE row trigger sees the rows the
//! statement wrote before it, an AFTER row trigger runs once the statement
//! is done and sees them all, a statement trigger sees the table before or
//! after. SPG refused such a query with 0A000, and fired AFTER row
//! triggers inside the statement.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
drop table if exists tw, tlog	
drop function if exists tw_row, tw_stmt	
create table tw (id int primary key, v int)	
create table tlog (seq serial, what text, id int, s bigint, n bigint)	
insert into tw select g, g from generate_series(1, 4) g	
create function tw_row() returns trigger language plpgsql as $$ declare s bigint; n bigint; begin select sum(v), count(*) into s, n from tw; insert into tlog (what, id, s, n) values (tg_when || ' ' || tg_op, coalesce(new.id, old.id), s, n); return coalesce(new, old); end $$	
create function tw_stmt() returns trigger language plpgsql as $$ declare s bigint; n bigint; begin select sum(v), count(*) into s, n from tw; insert into tlog (what, s, n) values (tg_when || ' stmt ' || tg_op, s, n); return null; end $$	
create trigger b1 before insert or update or delete on tw for each row execute function tw_row()	
create trigger a1 after insert or update or delete on tw for each row execute function tw_row()	
create trigger s0 before insert or update or delete on tw for each statement execute function tw_stmt()	
create trigger s1 after insert or update or delete on tw for each statement execute function tw_stmt()	
update tw set v = v * 10 where id <= 2	
delete from tw where id in (3, 4)	
insert into tw values (5, 5), (6, 6), (7, 7)	
insert into tw values (1, 100) on conflict (id) do update set v = excluded.v	
update tw set v = v + 1	
delete from tw where v > 100	
select seq, what, id, s, n from tlog order by seq	1|BEFORE stmt UPDATE||10|4\n2|BEFORE UPDATE|1|10|4\n3|BEFORE UPDATE|2|19|4\n4|AFTER UPDATE|1|37|4\n5|AFTER UPDATE|2|37|4\n6|AFTER stmt UPDATE||37|4\n7|BEFORE stmt DELETE||37|4\n8|BEFORE DELETE|3|37|4\n9|BEFORE DELETE|4|34|3\n10|AFTER DELETE|3|30|2\n11|AFTER DELETE|4|30|2\n12|AFTER stmt DELETE||30|2\n13|BEFORE stmt INSERT||30|2\n14|BEFORE INSERT|5|30|2\n15|BEFORE INSERT|6|35|3\n16|BEFORE INSERT|7|41|4\n17|AFTER INSERT|5|48|5\n18|AFTER INSERT|6|48|5\n19|AFTER INSERT|7|48|5\n20|AFTER stmt INSERT||48|5\n21|BEFORE stmt INSERT||48|5\n22|BEFORE stmt UPDATE||48|5\n23|BEFORE INSERT|1|48|5\n24|BEFORE UPDATE|1|48|5\n25|AFTER UPDATE|1|138|5\n26|AFTER stmt UPDATE||138|5\n27|AFTER stmt INSERT||138|5\n28|BEFORE stmt UPDATE||138|5\n29|BEFORE UPDATE|2|138|5\n30|BEFORE UPDATE|5|139|5\n31|BEFORE UPDATE|6|140|5\n32|BEFORE UPDATE|7|141|5\n33|BEFORE UPDATE|1|142|5\n34|AFTER UPDATE|2|143|5\n35|AFTER UPDATE|5|143|5\n36|AFTER UPDATE|6|143|5\n37|AFTER UPDATE|7|143|5\n38|AFTER UPDATE|1|143|5\n39|AFTER stmt UPDATE||143|5\n40|BEFORE stmt DELETE||143|5\n41|BEFORE DELETE|1|143|5\n42|AFTER DELETE|1|42|4\n43|AFTER stmt DELETE||42|4
select id, v from tw order by id	2|21\n5|6\n6|7\n7|8
drop table tw, tlog	
drop function tw_row, tw_stmt	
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
fn a_trigger_reads_its_table_as_postgres_shows_it() {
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
