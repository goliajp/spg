//! 9.2.0 — the operators an exclusion constraint may use, as PostgreSQL
//! 18.6 judges them: an access method without exclusion constraints, a
//! type with no default operator class for the method (an ordinary type
//! under GiST until btree_gist is installed), an operator the type lacks,
//! one that is not commutative, one outside the class's family. SPG took
//! `@>`, `<@`, `&<` and `&>` and refused `-|-` and `~=`.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
create table xo0 (a int, exclude using btree (a with =))	
create table xo1 (a int, exclude using btree (a with <>))	ERROR: 42809: operator <>(integer,integer) is not a member of operator family "integer_ops"\nDETAIL: The exclusion operator must be related to the index operator class for the constraint.
create table xo2 (a int, exclude using btree (a with <))	ERROR: 42809: operator <(integer,integer) is not commutative\nDETAIL: Only commutative operators can be used in exclusion constraints.
create table xo3 (a int, exclude using btree (a with &&))	ERROR: 42883: operator does not exist: integer && integer
create table xo4 (a text, exclude using btree (a with =))	
create table xo5 (a int, exclude using hash (a with =))	
create table xo6 (a int4range, exclude using gist (a with &&))	
create table xo7 (a int4range, exclude using gist (a with =))	
create table xo8 (a int4range, exclude using gist (a with -|-))	
create table xo9 (a int4range, exclude using gist (a with @>))	ERROR: 42809: operator @>(anyrange,anyrange) is not commutative\nDETAIL: Only commutative operators can be used in exclusion constraints.
create table xo10 (a int4range, exclude using gist (a with <@))	ERROR: 42809: operator <@(anyrange,anyrange) is not commutative\nDETAIL: Only commutative operators can be used in exclusion constraints.
create table xo11 (a int4range, exclude using gist (a with &<))	ERROR: 42809: operator &<(anyrange,anyrange) is not commutative\nDETAIL: Only commutative operators can be used in exclusion constraints.
create table xo12 (a int4range, exclude using gist (a with <<))	ERROR: 42809: operator <<(anyrange,anyrange) is not commutative\nDETAIL: Only commutative operators can be used in exclusion constraints.
create table xo13 (a int4range, exclude using btree (a with =))	
create table xo14 (a int4range, exclude using btree (a with &&))	ERROR: 42809: operator &&(anyrange,anyrange) is not a member of operator family "range_ops"\nDETAIL: The exclusion operator must be related to the index operator class for the constraint.
create table xo15 (a tsrange, exclude using gist (a with &&))	
create table xo16 (a int4multirange, exclude using gist (a with &&))	
create table xo17 (a box, exclude using gist (a with &&))	
create table xo18 (a box, exclude using gist (a with ~=))	
create table xo19 (a circle, exclude using gist (a with &&))	
create table xo20 (a inet, exclude using gist (a with &&))	ERROR: 42704: data type inet has no default operator class for access method "gist"
create table xo21 (a point, exclude using gist (a with ~=))	
create table xo22 (a int[], exclude using gin (a with &&))	ERROR: 0A000: access method "gin" does not support exclusion constraints
create table xo23 (a inet, exclude using btree (a with <>))	ERROR: 42809: operator <>(inet,inet) is not a member of operator family "network_ops"\nDETAIL: The exclusion operator must be related to the index operator class for the constraint.
create table xo24 (a inet, exclude using btree (a with =))	
create table xo25 (a cidr, exclude using hash (a with &&))	ERROR: 42809: operator &&(inet,inet) is not a member of operator family "network_ops"\nDETAIL: The exclusion operator must be related to the index operator class for the constraint.
create table xa (a int4range, exclude using gist (a with -|-))	
insert into xa values ('[1,3)'), ('[5,7)')	
insert into xa values ('[3,5)')	ERROR: 23P01: conflicting key value violates exclusion constraint "xa_a_excl"\nDETAIL: Key (a)=([3,5)) conflicts with existing key (a)=([1,3)).
insert into xa values ('[8,9)')	
select count(*) from xa	3
create table xb (a circle, exclude using gist (a with ~=))	
insert into xb values ('<(0,0),1>')	
insert into xb values ('<(0,0),1.0000001>')	ERROR: 23P01: conflicting key value violates exclusion constraint "xb_a_excl"\nDETAIL: Key (a)=(<(0,0),1.0000001>) conflicts with existing key (a)=(<(0,0),1>).
insert into xb values ('<(0,0),2>')	
insert into xb values ('<(5,5),1>')	
select count(*) from xb	3
create table xc (a int4multirange, exclude using gist (a with -|-))	
insert into xc values ('{[1,3)}')	
insert into xc values ('{[3,4)}')	ERROR: 23P01: conflicting key value violates exclusion constraint "xc_a_excl"\nDETAIL: Key (a)=({[3,4)}) conflicts with existing key (a)=({[1,3)}).
select count(*) from xc	1
create table xd (a point, exclude using gist (a with ~=))	
insert into xd values ('(1,1)')	
select count(*) from xd	1
create table xe (a box, b int4range, exclude using gist (a with &&, b with &&))	
insert into xe values ('(1,1),(0,0)', '[1,5)')	
insert into xe values ('(2,2),(0,0)', '[6,8)')	
insert into xe values ('(2,2),(0,0)', '[4,8)')	ERROR: 23P01: conflicting key value violates exclusion constraint "xe_a_b_excl"\nDETAIL: Key (a, b)=((2,2),(0,0), [4,8)) conflicts with existing key (a, b)=((1,1),(0,0), [1,5)).
select count(*) from xe	2
create table xf (a int, exclude (a with <>))	ERROR: 42809: operator <>(integer,integer) is not a member of operator family "integer_ops"\nDETAIL: The exclusion operator must be related to the index operator class for the constraint.
select 1	1
create extension btree_gist	
create table xg (room int, during int4range, exclude using gist (room with =, during with &&))	
insert into xg values (1, '[1,5)')	
insert into xg values (2, '[1,5)')	
insert into xg values (1, '[3,4)')	ERROR: 23P01: conflicting key value violates exclusion constraint "xg_room_during_excl"\nDETAIL: Key (room, during)=(1, [3,4)) conflicts with existing key (room, during)=(1, [1,5)).
select count(*) from xg	2
create table xh (a int, exclude using gist (a with <>))	
insert into xh values (1)	
insert into xh values (2)	ERROR: 23P01: conflicting key value violates exclusion constraint "xh_a_excl"\nDETAIL: Key (a)=(2) conflicts with existing key (a)=(1).
select count(*) from xh	1
create table xi (a text, exclude using gist (a with <))	ERROR: 42809: operator <(text,text) is not commutative\nDETAIL: Only commutative operators can be used in exclusion constraints.
select pg_get_constraintdef(oid) from pg_constraint where conrelid = 'xg'::regclass	EXCLUDE USING gist (room WITH =, during WITH &&)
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
fn exclusion_operators_are_judged_as_postgres_judges_them() {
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
