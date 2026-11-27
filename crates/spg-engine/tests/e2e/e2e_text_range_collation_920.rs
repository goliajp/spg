//! 9.2.0 — the bounds of a range of `text` or `varchar` compare under
//! the database's collation, as PostgreSQL's do: under `en_US`
//! `tr('a', 'B')` is a range and ranges sort `[a,b)` before `[A,B)`,
//! where SPG compared their bytes everywhere (construction, `<`, `@>`,
//! `&&`, `+`, `-`, `-|-` and ORDER BY). Under byte order the same
//! construction is misordered. The answers are PostgreSQL 18.6's, the
//! first set from an `en_US.utf8` database, the second from a `C` one.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL's answer under `en_US.utf8`: its rows,
/// columns joined by `|` and rows by `\n`, or its error's SQLSTATE and
/// message.
const EN_US: &str = r#"
create type tr4 as range (subtype = text)	
select r from (values (tr4('b', 'c')), (tr4('A', 'B')), (tr4('a', 'b')), (tr4('B', 'C'))) v(r) order by r	[a,b)\n[A,B)\n[b,c)\n[B,C)
create type tr5 as range (subtype = text)	
select tr5('a', 'B')	[a,B)
create type tr6 as range (subtype = text)	
select tr6('a', 'c') @> 'B'::text, tr6('A', 'C') @> 'b'::text	t|t
create type tr7 as range (subtype = text, collation = "C")	
select tr7('a', 'B')	ERROR: 22000: range lower bound must be less than or equal to range upper bound
create type vr1 as range (subtype = varchar)	
select vr1('a', 'B'), vr1('a', 'c') @> 'B'::varchar	[a,B)|t
create type nr1 as range (subtype = name)	
select nr1('B', 'a')	[B,a)
create type tr8 as range (subtype = text)	
select tr8('a', 'c') && tr8('B', 'd'), tr8('a', 'c') + tr8('B', 'd'), tr8('a', 'B') -|- tr8('B', 'c'), tr8('a', 'd') - tr8('B', 'c')	ERROR: 22000: result of range difference would not be contiguous
create type tr9 as range (subtype = text)	
create table t9 (r tr9)	
insert into t9 values (tr9('b', 'c')), (tr9('A', 'B')), (tr9('a', 'b')), (tr9('B', 'C'))	
select r from t9 order by r	[a,b)\n[A,B)\n[b,c)\n[B,C)
create type tr10 as range (subtype = text)	
create type tr11 as range (subtype = text)	
create type tr12 as range (subtype = text)	
select '[a,B)'::tr12	[a,B)
create type rr0 as range (subtype = text)	
select rr0('a', 'b') && rr0('B', 'c'), rr0('B', 'c') @> rr0('a', 'b')	f|f
create type rr1 as range (subtype = text)	
select rr1('a', 'c') * rr1('B', 'd')	[B,c)
create type rr2 as range (subtype = text)	
select rr2('A', 'b') + rr2('a', 'B')	[a,B)
create type rr3 as range (subtype = text)	
select range_merge(rr3('A', 'b'), rr3('a', 'B'))	[a,B)
create type rr4 as range (subtype = text)	
select rr4('a', 'b') << rr4('B', 'c'), rr4('a', 'B') &< rr4('a', 'b'), rr4('B', 'c') &> rr4('b', 'c'), rr4('B', 'c') >> rr4('a', 'b')	t|f|t|t
create type rr5 as range (subtype = text)	
select rr5('a', 'B') -|- rr5('B', 'c'), rr5('a', 'b') -|- rr5('B', 'c')	t|f
create type rr6 as range (subtype = text)	
select '{[a,b)}'::rr6_multirange < '{[B,c)}'::rr6_multirange	t
create type rr7 as range (subtype = text)	
select '{[B,c)}'::rr7_multirange @> 'b'::text, '{[a,c)}'::rr7_multirange @> rr7('B', 'c')	f|t
create type rr8 as range (subtype = text)	
select '{[a,b),[B,c)}'::rr8_multirange	{[a,b),[B,c)}
create type rr9 as range (subtype = text)	
select '{[a,b)}'::rr9_multirange + '{[B,c)}'::rr9_multirange, '{[a,c)}'::rr9_multirange * '{[B,d)}'::rr9_multirange, '{[a,d)}'::rr9_multirange - '{[B,c)}'::rr9_multirange	{[a,b),[B,c)}|{[B,c)}|{[a,B),[c,d)}
create type rr10 as range (subtype = text)	
select '{[a,b)}'::rr10_multirange << '{[B,c)}'::rr10_multirange, '{[a,b),[B,c)}'::rr10_multirange -|- rr10('c', 'd')	t|t
create type rr11 as range (subtype = text)	
select range_merge('{[a,b),[B,c)}'::rr11_multirange)	[a,c)
create type rr12 as range (subtype = text)	
select rr12('B', 'c') @> 'b'::text, 'b'::text <@ rr12('a', 'B')	f|t
create type rr13 as range (subtype = text)	
select rr13('a', 'b') < rr13('B', 'c'), rr13('B', 'c') > rr13('b', 'c')	t|t
create type rc1 as range (subtype = text, collation = "C")	
select rc1('A', 'b')	[A,b)
select rc1('a', 'B')	ERROR: 22000: range lower bound must be less than or equal to range upper bound
create type rc2 as range (subtype = text, collation = "C")	
create table trc2 (r rc2)	
insert into trc2 values (rc2('b', 'c')), (rc2('A', 'B')), (rc2('a', 'b')), (rc2('B', 'C'))	
select r from trc2 order by r	[A,B)\n[B,C)\n[a,b)\n[b,c)
create type rc3 as range (subtype = text, collation = "en_US")	
select rc3('a', 'B')	[a,B)
create type rc4 as range (subtype = varchar, collation = "C")	
select rc4('a', 'B')	ERROR: 22000: range lower bound must be less than or equal to range upper bound
create type rc5 as range (subtype = text, collation = "POSIX")	
select rc5('a', 'B')	ERROR: 22000: range lower bound must be less than or equal to range upper bound
"#;

/// The same under a `C` database.
const BYTES: &str = r#"
create type trc as range (subtype = text)	
select trc('A', 'b')	[A,b)
select trc('a', 'B')	ERROR: 22000: range lower bound must be less than or equal to range upper bound
create table tc (r trc)	
insert into tc values (trc('b', 'c')), (trc('A', 'B')), (trc('a', 'b')), (trc('B', 'C'))	
select r from tc order by r	[A,B)\n[B,C)\n[a,b)\n[b,c)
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

fn run(mut e: Engine, cases: &str) {
    let mut wrong = Vec::new();
    for line in cases.lines().filter(|l| !l.is_empty()) {
        let (sql, want) = line.split_once('\t').unwrap();
        let got = answer(&mut e, sql);
        if got != want {
            wrong.push(format!("{sql}\n  want {want}\n  got  {got}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn text_range_bounds_follow_the_database_collation() {
    let mut e = Engine::new();
    e.declare_database_collation("en_US.UTF-8").unwrap();
    run(e, EN_US);
}

#[test]
fn text_range_bounds_compare_bytes_under_c() {
    run(Engine::new(), BYTES);
}

/// Two databases with different collations answering on one thread each
/// compare under their own: the collation a statement uses is its own
/// database's, not the one the thread's last statement left behind.
#[test]
fn each_database_compares_under_its_own_collation() {
    let mut bytes = Engine::new();
    let mut en_us = Engine::new();
    en_us.declare_database_collation("en_US.UTF-8").unwrap();
    for sql in [
        "create type tq as range (subtype = text)",
        "create table tq1 (r tq)",
        "insert into tq1 values (tq('a', 'b')), (tq('B', 'C'))",
    ] {
        answer(&mut bytes, sql);
        answer(&mut en_us, sql);
    }
    let sorted = "select r from tq1 order by r";
    let misordered = "select tq('a', 'B')::text";
    answer(&mut en_us, "select 1");
    assert_eq!(answer(&mut bytes, sorted), "[B,C)\\n[a,b)");
    answer(&mut bytes, "select 1");
    assert_eq!(answer(&mut en_us, sorted), "[a,b)\\n[B,C)");
    answer(&mut en_us, "select 1");
    assert_eq!(
        answer(&mut bytes, misordered),
        "ERROR: 22000: range lower bound must be less than or equal to range upper bound"
    );
    answer(&mut bytes, "select 1");
    assert_eq!(answer(&mut en_us, misordered), "[a,B)");
    // a parameterless prepared SELECT enters by its own door
    let prepared = bytes
        .prepare_select_streaming("select tq('a', 'B')::text")
        .unwrap()
        .stmt;
    answer(&mut en_us, misordered);
    let got = bytes.execute_prepared_select_no_params(&prepared, spg_engine::CancelToken::none());
    assert!(got.is_err(), "{got:?}");
}
