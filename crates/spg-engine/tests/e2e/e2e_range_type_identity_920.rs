//! 9.2.0 — a value of a range type a user declares is of that type: two
//! range types over one subtype do not compare (`rk8 = rk9`), a column of
//! one takes no other range, `pg_typeof` and errors name it (`rk13 +
//! integer`, `rk12[]`), and a call of a range type's name with one string,
//! NULL or value of the type is a cast to it, for the built-in range and
//! multirange types too (`int4range('[1,3]')`). The answers are
//! PostgreSQL 18.6's in an `en_US.utf8` database.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL's answer: its rows, columns joined by `|`
/// and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
create type rk1 as range (subtype = text)	
select pg_typeof(rk1('a', 'b')), pg_typeof('{[a,b)}'::rk1_multirange)	rk1|rk1_multirange
create type rk2 as range (subtype = float8)	
select pg_typeof(rk2(1, 2)), rk2(1, 2)::text	rk2|[1,2)
create type rk3 as range (subtype = text)	
create table trk3 (r rk3)	
insert into trk3 values (rk3('a', 'b'))	
select pg_typeof(r), pg_typeof(r * r) from trk3	rk3|rk3
create type rk4 as range (subtype = text)	
select rk4multirange(rk4('a', 'b'), rk4('c', 'd'))	ERROR: 42883: function rk4multirange(rk4, rk4) does not exist
create type rk5 as range (subtype = text)	
select rk5('[a,c)')	[a,c)
create type rk6 as range (subtype = text)	
select rk6('[a,c)'::text)	[a,c)
create type rk7 as range (subtype = text)	
select rk7(1, 2, 3, 4)	ERROR: 42883: function rk7(integer, integer, integer, integer) does not exist
create type rk8 as range (subtype = int8)	
create type rk9 as range (subtype = int8)	
select rk8(1, 2) = rk9(1, 2)	ERROR: 42883: operator does not exist: rk8 = rk9
create type rk10 as range (subtype = int8)	
select rk10(1, 2) = int8range(1, 2)	ERROR: 42883: operator does not exist: rk10 = int8range
create type rk11 as range (subtype = int8)	
create table trk11 (r rk11)	
insert into trk11 values (int8range(1, 2))	ERROR: 42804: column "r" is of type rk11 but expression is of type int8range
create type rk12 as range (subtype = int8)	
select array[rk12(1, 2)], pg_typeof(array[rk12(1, 2)])	{"[1,2)"}|rk12[]
create type rk13 as range (subtype = text)	
select rk13('a', 'b') + 1	ERROR: 42883: operator does not exist: rk13 + integer
create type rk14 as range (subtype = int8)	
select pg_typeof(range_merge(rk14(1, 2), rk14(3, 4))), pg_typeof(lower(rk14(1, 2)))	rk14|bigint
create type rk15 as range (subtype = int8)	
select pg_typeof(rk15_multirange(rk15(1, 2)))	rk15_multirange
select int4range(1, 2) = int8range(1, 2)	ERROR: 42883: operator does not exist: int4range = int8range
select int4range(1, 2) < int8range(1, 2)	ERROR: 42883: operator does not exist: int4range < int8range
select int4range(1, 2) @> int8range(1, 2)	ERROR: 42883: operator does not exist: int4range @> int8range
create table rkx1 (a int4range, b int8range)	
select * from rkx1 where a = b	ERROR: 42883: operator does not exist: int4range = int8range
create type rkx2 as range (subtype = int8)	
create type rkx3 as range (subtype = int8)	
create table rkx4 (a rkx2, b rkx3)	
select * from rkx4 where a = b	ERROR: 42883: operator does not exist: rkx2 = rkx3
create type rkx5 as range (subtype = int8)	
create type rkx6 as range (subtype = int8)	
select rkx5(1, 2) && rkx6(1, 2), rkx5(1, 2) + rkx6(3, 4)	ERROR: 42883: operator does not exist: rkx5 && rkx6
create type rkx7 as range (subtype = int8)	
select rkx7(1, 2) = '[1,2)', '[1,2)' = rkx7(1, 2), rkx7(1, 2) @> 1::bigint, rkx7(1, 2) @> 1	ERROR: 42883: operator does not exist: rkx7 @> integer
create type ra1 as range (subtype = int8)	
select ra1('[1,3]')	[1,3]
create type ra2 as range (subtype = int8)	
select ra2(1)	ERROR: 42883: function ra2(integer) does not exist
create type ra3 as range (subtype = int8)	
select ra3(null)	
create type ra4 as range (subtype = int8)	
select ra4('[1,3]'::varchar), pg_typeof(ra4('[1,3]'::varchar))	[1,3]|ra4
create type ra5 as range (subtype = int8)	
select ra5(ra5(1, 2))	[1,2)
create type ra6 as range (subtype = int8)	
select ra6('nope')	ERROR: 22P02: malformed range literal: "nope"\nDETAIL: Missing left parenthesis or bracket.
create type ra7 as range (subtype = int8)	
select ra7(1, 2, '[]', 4)	ERROR: 42883: function ra7(integer, integer, unknown, integer) does not exist
create type ra8 as range (subtype = int8)	
select ra8()	ERROR: 42883: function ra8() does not exist
select int4range('[1,3]'), int4range(1)	ERROR: 42883: function int4range(integer) does not exist
create type ra9 as range (subtype = int8)	
select ra9(int8range(1, 2))	ERROR: 42883: function ra9(int8range) does not exist
select int4range('[1,3]')	[1,4)
select int4range(1)	ERROR: 42883: function int4range(integer) does not exist
select int8range(null)	
select numrange('[1.5,2]'::text)	[1.5,2]
select daterange(daterange('2020-01-01', '2020-02-01'))	[2020-01-01,2020-02-01)
select tstzrange('nope')	ERROR: 22P02: malformed range literal: "nope"\nDETAIL: Missing left parenthesis or bracket.
select int4multirange('{[1,2)}')	{[1,2)}
select int4multirange('[1,2)')	ERROR: 22P02: malformed multirange literal: "[1,2)"\nDETAIL: Missing left brace.
select int4multirange(int4range(1, 2))	{[1,2)}
select int4range(int8range(1, 2))	ERROR: 42883: function int4range(int8range) does not exist
create table ri1 (r int4range)	
insert into ri1 values (int8range(1, 2))	ERROR: 42804: column "r" is of type int4range but expression is of type int8range
create type ri2 as range (subtype = int8)	
create type ri3 as range (subtype = int8)	
create table ri4 (r ri2)	
insert into ri4 values (ri3(1, 2))	ERROR: 42804: column "r" is of type ri2 but expression is of type ri3
create type ri5 as range (subtype = int8)	
create table ri6 (r ri5)	
insert into ri6 values ('[1,2)'), (ri5(3, 4))	
select r from ri6 order by r	[1,2)\n[3,4)
create type ri7 as range (subtype = int8)	
create table ri8 (r ri7)	
insert into ri8 values (int8range(1, 2)::text::ri7)	
select r from ri8	[1,2)
create type ri9 as range (subtype = int8)	
create table ri10 (r ri9)	
insert into ri10 select int8range(1, 2)	ERROR: 42804: column "r" is of type ri9 but expression is of type int8range
create type ri11 as range (subtype = int8)	
create table ri12 (r ri11)	
insert into ri12 values (ri11(1, 2))	
update ri12 set r = int8range(1, 3)	ERROR: 42804: column "r" is of type ri11 but expression is of type int8range
create type ri13 as range (subtype = int8)	
create table ri14 (r ri13, m ri13_multirange)	
insert into ri14 values (ri13(1, 2), '{[1,2)}')	
insert into ri14 (m) values (int8multirange(int8range(1, 2)))	ERROR: 42804: column "m" is of type ri13_multirange but expression is of type int8multirange
create type rd1 as range (subtype = int8)	
select x + 1 from (select rd1(1, 2) as x) s	ERROR: 42883: operator does not exist: rd1 + integer
create type rd2 as range (subtype = int8)	
create table trd2 (x rd2)	
insert into trd2 values (rd2(1, 2))	
select x + 1 from (select x from trd2 union all select x from trd2) s	ERROR: 42883: operator does not exist: rd2 + integer
create type rd3 as range (subtype = int8)	
select rd3(1, 2) collate "C"	ERROR: 42804: collations are not supported by type rd3
create type rd4 as range (subtype = int8)	
create table trd4 (x rd4)	
insert into trd4 values (int8range(1, 2))	ERROR: 42804: column "x" is of type rd4 but expression is of type int8range
create type rd5 as range (subtype = int8)	
select x * 2 from (values (rd5(1, 2))) v(x)	ERROR: 42883: operator does not exist: rd5 * integer
select int4range(1, 2) collate "C"	ERROR: 42804: collations are not supported by type int4range
create table tco (r int4range)	
select r collate "C" from tco	ERROR: 42804: collations are not supported by type int4range
create type rco as range (subtype = text)	
create table tco2 (r rco)	
select r collate "C" from tco2	ERROR: 42804: collations are not supported by type rco
create type ru1 as range (subtype = int8)	
create table tu1 (x ru1)	
update tu1 set x = x + 1	ERROR: 42883: operator does not exist: ru1 + integer
create type ru2 as range (subtype = int8)	
create table tu2 (x ru2)	
insert into tu2 values (null)	
select pg_typeof(x) from (select x from tu2 union all select x from tu2) s	ru2\nru2
create type ru3 as range (subtype = int8)	
select x + 1 from (select '{[1,2)}'::ru3_multirange as x) s	ERROR: 42883: operator does not exist: ru3_multirange + integer
create type rv1 as range (subtype = int8)	
create table tv1 (x rv1 default '[1,2)')	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'tv1'::regclass	'[1,2)'::rv1
create type rv2 as range (subtype = int8)	
create view vv2 as select '[1,2)'::rv2 as x	
select pg_get_viewdef('vv2'::regclass)	 SELECT '[1,2)'::rv2 AS x;
create type rv3 as range (subtype = int8)	
create table tv3 (x rv3 check (x <> 'empty'))	
select pg_get_constraintdef(oid) from pg_constraint where conrelid = 'tv3'::regclass	CHECK ((x <> 'empty'::rv3))
create type rv4 as range (subtype = int8)	
create table tv4 (x rv4)	
alter table tv4 alter column x type int using 1	
select pg_typeof(x) from tv4	
create type rv5 as range (subtype = int8)	
create table tv5 (x int)	
alter table tv5 alter column x type rv5	ERROR: 42804: column "x" cannot be cast automatically to type rv5
create type rv6 as range (subtype = int8)	
create table tv6 (x rv6 default '[1,3]', y rv6[] default '{"[1,2)"}', z rv6_multirange default '{}')	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'tv6'::regclass order by adnum	'[1,3]'::rv6\n'{"[1,2)"}'::rv6[]\n'{}'::rv6_multirange
create table tb2 (x int)	
alter table tb2 alter column x type int4range	ERROR: 42804: column "x" cannot be cast automatically to type int4range
create table tb3 (x text)	
alter table tb3 alter column x type int4range	ERROR: 42804: column "x" cannot be cast automatically to type int4range
create type rw2 as range (subtype = text)	
create table tw2 (x rw2 collate "C")	ERROR: 42804: collations are not supported by type rw2
create type ra as range (subtype = bigint)	
create table dk (a ra[] default '{"[1,2)"}'::public.ra[], b ra[] default '{"[1,2)"}'::ra[], c ra default '[1,2)'::public.ra)	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'dk'::regclass order by adnum	'{"[1,2)"}'::ra[]\n'{"[1,2)"}'::ra[]\n'[1,2)'::ra
set search_path = ''	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'public.dk'::regclass order by adnum	'{"[1,2)"}'::public.ra[]\n'{"[1,2)"}'::public.ra[]\n'[1,2)'::public.ra
set search_path = public	
create type mo as enum ('a')	
create table dke (a mo[] default '{a}'::public.mo[], b mo[] default '{a}'::mo[])	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'dke'::regclass order by adnum	'{a}'::mo[]\n'{a}'::mo[]
set search_path = ''	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'public.dke'::regclass order by adnum	'{a}'::public.mo[]\n'{a}'::public.mo[]
set search_path = public	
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
            // the wire sends an unsupported operation's message bare
            let primary = primary.strip_prefix("unsupported: ").unwrap_or(primary);
            let detail = detail.and_then(|d| d.lines().next());
            let detail = detail.map_or(String::new(), |d| format!("\\nDETAIL: {d}"));
            format!("ERROR: {code}: {primary}{detail}")
        }
    }
}

fn engine() -> Engine {
    let mut e = Engine::new();
    e.declare_database_collation("en_US.UTF-8").unwrap();
    e
}

#[test]
fn a_user_range_value_is_of_its_own_type() {
    let mut e = engine();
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

/// The refusals carry PostgreSQL's hint.
#[test]
fn refusals_name_the_type_and_hint() {
    let mut e = engine();
    e.execute("create type rh as range (subtype = text)")
        .unwrap();
    let casts = " You might need to add explicit type casts.";
    for (sql, primary, hint) in [
        (
            "select rh(1, 2, 3, 4)",
            "function rh(integer, integer, integer, integer) does not exist",
            "No function matches the given name and argument types.",
        ),
        (
            "select rh('a', 'b') + 1",
            "operator does not exist: rh + integer",
            "No operator matches the given name and argument types.",
        ),
        // refused as the row is computed, past the statement's own check
        (
            "select x + 1 from (select rh('a', 'b') as x) s",
            "operator does not exist: rh + integer",
            "No operator matches the given name and argument types.",
        ),
    ] {
        let err = e.execute(sql).unwrap_err();
        let (_, msg) = spg_engine::sqlstate::error_to_wire(&err);
        let (got, _, got_hint) = spg_engine::sqlstate::split_detail_and_hint(&msg);
        assert_eq!(got, primary, "{sql}");
        assert_eq!(got_hint, Some(format!("{hint}{casts}").as_str()), "{sql}");
    }
}

/// A type's name follows the search path: qualified while its schema is
/// off the path, bare once it is on it, in one session.
#[test]
fn a_types_name_follows_the_search_path() {
    let mut e = engine();
    for sql in [
        "create schema rsq",
        "create type rsq.rq as range (subtype = int8)",
    ] {
        e.execute(sql).unwrap();
    }
    let named = |e: &mut Engine, sql: &str| answer(e, sql);
    assert_eq!(
        named(&mut e, "select rsq.rq(1, 2) + 1"),
        "ERROR: 42883: operator does not exist: rsq.rq + integer"
    );
    e.execute("set search_path = rsq, public").unwrap();
    assert_eq!(
        named(&mut e, "select rq(1, 2) + 1"),
        "ERROR: 42883: operator does not exist: rq + integer"
    );
}
