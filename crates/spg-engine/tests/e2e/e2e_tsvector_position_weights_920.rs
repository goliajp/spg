//! 9.2.0 — a tsvector keeps a weight for each position, as PostgreSQL
//! 18.6 does. SPG kept one per lexeme: `'a:1A,3'` read back as `'a':1,3A`,
//! and every function reading or writing weights followed it. Its text
//! input is read as PostgreSQL reads it, refused with PostgreSQL's errors,
//! and tsvectors sort in PostgreSQL's order.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
select 'a:1A,3 b:2 c'::tsvector	'a':1A,3 'b':2 'c'
select '{"\\101","\\001",ab}'::"char"[]::text	{A,,a}
select 'a:3,1A,2B,2C'::tsvector	'a':1A,2B,3
select 'a:1D'::tsvector, 'a:1d,2b'::tsvector	'a':1|'a':1,2B
select * from unnest('a:1A,3B,5 b:2'::tsvector)	a|{1,3,5}|{A,B,D}\nb|{2}|{D}
select setweight('a:1A,3 b:2'::tsvector, 'C')	'a':1C,3C 'b':2C
select setweight('a:1A,3 b:2 c:4D'::tsvector, 'B', '{a,c}')	'a':1B,3B 'b':2 'c':4B
select ts_filter('a:1A,3 b:2B c:4'::tsvector, '{a}')	'a':1A
select ts_filter('a:1A,3 b:2B c:4'::tsvector, '{d}')	'a':3 'c':4
select 'a:1A,3 b:2'::tsvector || 'a:2B c:1C'::tsvector	'a':1A,3,5B 'b':2 'c':4C
select strip('a:1A,3 b:2'::tsvector)	'a' 'b'
select ts_delete('a:1A,3 b:2'::tsvector, 'b')	'a':1A,3
select 'a:1A,3'::tsvector @@ 'a:A'::tsquery, 'a:1A,3'::tsvector @@ 'a:D'::tsquery, 'a:1A,3'::tsvector @@ 'a:B'::tsquery	t|t|f
select 'a:1A,3 b:4'::tsvector @@ 'a:D <-> b'::tsquery, 'a:1A,3 b:4'::tsvector @@ 'a:A <-> b'::tsquery, 'a:1A,3 b:2'::tsvector @@ 'a:A <-> b'::tsquery	t|f|t
select ts_rank('a:1A,3 b:2'::tsvector, 'a'::tsquery), ts_rank('a:1,3 b:2'::tsvector, 'a'::tsquery), ts_rank('a:1A,3A b:2'::tsvector, 'a'::tsquery)	0.6231253|0.075990885|0.75990885
select ts_rank_cd('a:1A,3 b:2'::tsvector, 'a & b'::tsquery), ts_rank_cd('a:1,3 b:2'::tsvector, 'a & b'::tsquery)	0.28181818|0.2
select 'a:1A,3'::tsvector = 'a:1,3A'::tsvector, 'a:1A,3'::tsvector < 'a:1,3A'::tsvector, 'a:1A'::tsvector < 'a:1B'::tsvector	f|t|t
select tsvector_to_array('a:1A,3 b:2'::tsvector), array_to_tsvector('{a,b}')	{a,b}|'a' 'b'
select length('a:1A,3 b:2'::tsvector)	2
create temp table tw (v tsvector)	
insert into tw values ('a:1A,3 b:2B'), ('a:2 c:1C')	
select * from ts_stat('select v from tw') order by 1	a|2|3\nb|1|1\nc|1|1
select * from ts_stat('select v from tw', 'a') order by 1	a|1|1
select * from ts_stat('select v from tw', 'ab') order by 1	a|1|1\nb|1|1
select ts_headline('simple', 'x a y', 'a'::tsquery)	x <b>a</b> y
select 'a:1A,1B'::tsvector, 'a:1,1A'::tsvector, 'a:1A,1'::tsvector	'a':1A|'a':1A|'a':1A
select 'a:1A a:1B a:2c'::tsvector, 'a:20000A'::tsvector, 'a:1A,2b c:3D'::tsvector	'a':1A,2C|'a':16383A|'a':1A,2B 'c':3
select 'b:2A a:1'::tsvector, 'x:1a y:2B,1C'::tsvector	'a':1 'b':2A|'x':1A 'y':1C,2B
select v from (values ('a:1A'::tsvector), ('a:1B'), ('a:1'), ('a:2'), ('a:1,2'), ('a'), ('b:1'), ('ab:1'), ('a:1A,3'), ('a:1,3A'), ('a b'), ('aa'), ('c:1 d:2')) t(v) order by v	'a'\n'aa'\n'a':2\n'a':1A\n'a':1B\n'a':1\n'ab':1\n'b':1\n'a' 'b'\n'a':1A,3\n'a':1,3A\n'a':1,2\n'c':1 'd':2
select v1 = v2, v1 < v2, v1 > v2 from (values ('a:1A'::tsvector, 'a:1'::tsvector), ('a'::tsvector, 'a:1'::tsvector), ('a:1,2'::tsvector, 'a:3'::tsvector), ('ab'::tsvector, 'b'::tsvector), ('a:2'::tsvector, 'a:1'::tsvector)) t(v1, v2)	f|t|f\nf|t|f\nf|f|t\nf|f|t\nf|t|f
select 'a:1A,3 b:2'::tsvector @@ 'a:AB'::tsquery, 'a:1C'::tsvector @@ 'a:AB'::tsquery, 'a'::tsvector @@ 'a:A'::tsquery, 'ab:1A'::tsvector @@ 'a:*A'::tsquery, 'ab:1'::tsvector @@ 'a:*A'::tsquery	t|f|t|t|f
select ts_rank(setweight(to_tsvector('simple', 'a b c'), 'A') || to_tsvector('simple', 'a d'), 'a'::tsquery), ts_rank_cd('a:1A,5 b:2B,9'::tsvector, 'a & b'::tsquery), ts_rank('{0.5,0.6,0.7,0.8}', 'a:1A,3B b:2C'::tsvector, 'a | b'::tsquery)	0.6231253|0.6497619|0.47874263
select strip('a:1A,3 b:2'::tsvector), length('a:1A,3 b:2 c'::tsvector), tsvector_to_array('b:1A a:2'::tsvector), ts_delete('a:1A,3 b:2B c'::tsvector, array['a','c'])	'a' 'b'|3|{a,b}|'b':2B
select setweight('a:1,2B b:3'::tsvector, 'd'), setweight('a:1,2B b:3'::tsvector, 'a', '{b,zz}')	'a':1,2 'b':3|'a':1,2B 'b':3A
select to_json('a:1A,3 b'::tsvector), to_jsonb('a:1A,3 b'::tsvector), 'a:1A,3 b'::tsvector::text	"'a':1A,3 'b'"|"'a':1A,3 'b'"|'a':1A,3 'b'
select * from unnest('x:1A,2B,3C,4 y z:5'::tsvector)	x|{1,2,3,4}|{A,B,C,D}\ny||\nz|{5}|{D}
create temp table tw2 (v tsvector)	
insert into tw2 values ('a:1A,3B b:2B c'), ('a:2 c:1C,4'), ('d')	
select * from ts_stat('select v from tw2') order by 1	a|2|3\nb|1|1\nc|2|3\nd|1|1
select * from ts_stat('select v from tw2', 'b') order by 1	a|1|1\nb|1|1
select * from ts_stat('select v from tw2', 'cd') order by 1	a|1|1\nc|1|2
select * from ts_stat('select v from tw2', 'abcd') order by 1	a|2|3\nb|1|1\nc|1|2
select v, v @@ 'a:B'::tsquery from tw2 order by v	'd'|f\n'a':2 'c':1C,4|f\n'a':1A,3B 'b':2B 'c'|t
select 'a\ b c\:d e\\'::tsvector	'a b' 'c:d' 'e\\'
select E'a\\'::tsvector	ERROR: 42601: there is no escaped character: "a\"
select '''a''''b'':1 c'::tsvector	'a''b':1 'c'
select '''a''b'::tsvector	'a' 'b'
select 'a''b:1'::tsvector	'a''b':1
select 'a:1A2,3'::tsvector, 'a:1DA'::tsvector, 'a:1*'::tsvector	'a':1A,3|'a':1A|'a':1A
select 'a:1AB'::tsvector	ERROR: 42601: syntax error in tsvector: "a:1AB"
select 'a:1AD'::tsvector	ERROR: 42601: syntax error in tsvector: "a:1AD"
select ':1'::tsvector	':1'
select ''':1'::tsvector	ERROR: 42601: syntax error in tsvector: "':1"
select E'a\tb'::tsvector, E'a\vb'::tsvector, E'a\fb'::tsvector	'a' 'b'|'a' 'b'|'a' 'b'
select 'é:1A ü'::tsvector	'é':1A 'ü'
select 'a:1 a:2B a'::tsvector	'a':1,2B
select 'a:001,02'::tsvector	'a':1,2
create temp table tv (v tsvector)	
insert into tv values ('a:0')	ERROR: 42601: wrong position info in tsvector: "a:0"
insert into tv values ('a:x')	ERROR: 42601: syntax error in tsvector: "a:x"
select ts_filter('a:1A b c:2'::tsvector, '{a,d}'::"char"[])	'a':1A 'c':2
select ts_filter('a:1A b c:2'::tsvector, '{a,d}')	'a':1A 'c':2
select ts_filter('a:1A b c:2', '{a,d}')	'a':1A 'c':2
select ts_filter('a:1A'::tsvector, '{x}')	ERROR: 22023: unrecognized weight: "x"
select ts_filter('a:1A'::tsvector, '{a,NULL}')	ERROR: 22004: weight array may not contain nulls
select ts_filter('a:1A'::tsvector, '{}')	
select pg_typeof(ts_filter('a:1A'::tsvector, '{a}')), ts_filter(null, '{a}'), ts_filter('a:1A'::tsvector, null)	tsvector||
select ts_filter('a:1A'::tsvector, '{A}')	'a':1A
select ts_filter('a:1A'::tsvector, array['a'])	ERROR: 42883: function ts_filter(tsvector, text[]) does not exist
select ts_filter('a:1A,2B,3 b:4C'::tsvector, '{a,c}')	'a':1A 'b':4C
select array_to_tsvector('{a,b}'), array_to_tsvector('{b,a,a}'::text[]), array_to_tsvector(array['x'])	'a' 'b'|'a' 'b'|'x'
select array_to_tsvector('{a,NULL}')	ERROR: 22004: lexeme array may not contain nulls
select array_to_tsvector('{a,""}')	ERROR: 2200F: lexeme array may not contain empty strings
select ts_delete('a b c'::tsvector, array['a',null])	'b' 'c'
select ts_delete('a b {a}'::tsvector, '{a}')	'a' 'b'
select ts_delete('a:1A b'::tsvector, array['a','zz'])	'b'
select ts_delete('a b', array['a'])	'b'
select ts_delete('a b'::tsvector, 1)	ERROR: 42883: function ts_delete(tsvector, integer) does not exist
SELECT ts_delete('cat:3 dog:7 fish:12', 'dog')	'cat':3 'fish':12
create temp table tt (x text, w text)	
insert into tt values ('a:1A b', '{a}')	
select ts_delete(x, 'a') from tt	ERROR: 42883: function ts_delete(text, unknown) does not exist
select ts_filter(x, '{a}') from tt	ERROR: 42883: function ts_filter(text, unknown) does not exist
select ts_filter(x::tsvector, w) from tt	ERROR: 42883: function ts_filter(tsvector, text) does not exist
select array_to_tsvector(w) from tt	ERROR: 42883: function array_to_tsvector(text) does not exist
select ts_delete(x::tsvector, w) from tt	'a':1A 'b'
select 'a:70000'::tsvector	'a':16383
select 'a:0'::tsvector	ERROR: 42601: wrong position info in tsvector: "a:0"
select 'a:16384,16383B'::tsvector	'a':16383B
select 'a:'::tsvector	ERROR: 42601: syntax error in tsvector: "a:"
select 'a:x'::tsvector	ERROR: 42601: syntax error in tsvector: "a:x"
select ''''::tsvector	ERROR: 42601: syntax error in tsvector: "'"
select 'a:1,'::tsvector	ERROR: 42601: syntax error in tsvector: "a:1,"
select 'a:1Z'::tsvector	ERROR: 42601: syntax error in tsvector: "a:1Z"
select ''::tsvector	
select 'a b:1:2'::tsvector	ERROR: 42601: syntax error in tsvector: "a b:1:2"
select 'a:1A,'::tsvector	ERROR: 42601: syntax error in tsvector: "a:1A,"
select '''a'::tsvector	ERROR: 42601: syntax error in tsvector: "'a"
select 'aaaaaa'::tsvector < 'b:1'::tsvector, 'aaaaaa'::tsvector > 'b:1'::tsvector, 'aaaaaa'::tsvector = 'b:1'::tsvector	f|t|f
select v from (values ('aaaaaa'::tsvector), ('b:1')) t(v) order by v	'b':1\n'aaaaaa'
"#;

fn answer(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => (rows.iter())
            .map(|r| {
                (r.values.iter())
                    .map(|v| match v {
                        spg_storage::Value::Null => String::new(),
                        spg_storage::Value::Bool(b) => String::from(if *b { "t" } else { "f" }),
                        v => spg_engine::eval::value_to_text(v),
                    })
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect::<Vec<_>>()
            .join("\\n"),
        Ok(_) => String::new(),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            format!("ERROR: {code}: {}", msg.lines().next().unwrap_or(""))
        }
    }
}

#[test]
fn weights_are_kept_per_position() {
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
