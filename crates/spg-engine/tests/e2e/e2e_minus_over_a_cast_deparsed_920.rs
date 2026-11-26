//! 9.2.0 — a minus over a cast constant, and a number cast to its own
//! type, in a column default, a CHECK and a view as PostgreSQL 18.6's
//! deparse prints them: the analysis folds `- '5'::int` into `(- 5)`,
//! `5::int` into `5` and `1.5::numeric` into `1.5`, and negates a time as
//! the interval it casts to. SPG kept the text as written.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
create table a_d0 (c int default '5'::int)	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'a_d0'::regclass	5
create table a_d1 (c int default - '5'::int)	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'a_d1'::regclass	(- 5)
create table a_d2 (c int default -('5'::int))	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'a_d2'::regclass	(- 5)
create table a_d3 (c int default - 5::int)	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'a_d3'::regclass	(- 5)
create table a_d4 (c bigint default - 5::bigint)	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'a_d4'::regclass	(- (5)::bigint)
create table a_d5 (c bigint default - '5'::bigint)	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'a_d5'::regclass	(- '5'::bigint)
create table a_d6 (c int default - (- '5'::int))	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'a_d6'::regclass	(- (- 5))
create table a_d7 (c numeric default 1.5::numeric(4,1))	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'a_d7'::regclass	1.5::numeric(4,1)
create table a_d8 (c numeric default -1.5::numeric(4,1))	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'a_d8'::regclass	(- 1.5::numeric(4,1))
create table a_d9 (c numeric default - '1.5'::numeric)	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'a_d9'::regclass	(- 1.5)
create table a_d10 (c numeric default -'1.5'::numeric(4,1))	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'a_d10'::regclass	(- 1.5::numeric(4,1))
create table a_d11 (c interval default - '01:00'::time)	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'a_d11'::regclass	(- ('01:00:00'::time without time zone)::interval)
create table a_d12 (c time default '01:00'::time)	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'a_d12'::regclass	'01:00:00'::time without time zone
create table a_d13 (c interval default -'1 day'::interval)	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'a_d13'::regclass	(- '1 day'::interval)
create table a_d14 (c float8 default - '1.5'::float8)	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'a_d14'::regclass	(- '1.5'::double precision)
create table a_d15 (c real default - '1.5'::real)	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'a_d15'::regclass	(- '1.5'::real)
create table a_d16 (c smallint default - '3'::smallint)	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'a_d16'::regclass	(- '3'::smallint)
create table a_d17 (c int default - '5'::int + 1)	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'a_d17'::regclass	((- 5) + 1)
create table a_d18 (c int default abs(- '5'::int))	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'a_d18'::regclass	abs((- 5))
create table a_d19 (c numeric default - 2.5)	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'a_d19'::regclass	'-2.5'::numeric
create table a_d20 (c int default - 5)	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'a_d20'::regclass	'-5'::integer
create table a_d21 (c text default 'x'::varchar)	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'a_d21'::regclass	'x'::character varying
create table b_c0 (a int, check (a > - '5'::int))	
select pg_get_constraintdef(oid) from pg_constraint where conrelid = 'b_c0'::regclass	CHECK ((a > (- 5)))
create view b_v0 as select - '5'::int as x	
select pg_get_viewdef('b_v0'::regclass)	 SELECT (- 5) AS x;
create table b_c1 (a int, check (a > - 5::int))	
select pg_get_constraintdef(oid) from pg_constraint where conrelid = 'b_c1'::regclass	CHECK ((a > (- 5)))
create view b_v1 as select - 5::int as x	
select pg_get_viewdef('b_v1'::regclass)	 SELECT (- 5) AS x;
create table b_c2 (a int, check (a > -1.5::numeric(4,1)))	
select pg_get_constraintdef(oid) from pg_constraint where conrelid = 'b_c2'::regclass	CHECK (((a)::numeric > (- 1.5::numeric(4,1))))
create view b_v2 as select -1.5::numeric(4,1) as x	
select pg_get_viewdef('b_v2'::regclass)	 SELECT (- 1.5::numeric(4,1)) AS x;
create table b_c3 (a int, check (a > - '1.5'::numeric))	
select pg_get_constraintdef(oid) from pg_constraint where conrelid = 'b_c3'::regclass	CHECK (((a)::numeric > (- 1.5)))
create view b_v3 as select - '1.5'::numeric as x	
select pg_get_viewdef('b_v3'::regclass)	 SELECT (- 1.5) AS x;
create table b_c4 (a int, check (a > - '01:00'::time))	ERROR: 42883: operator does not exist: integer > interval
select pg_get_constraintdef(oid) from pg_constraint where conrelid = 'b_c4'::regclass	ERROR: 42P01: relation "b_c4" does not exist
create view b_v4 as select - '01:00'::time as x	
select pg_get_viewdef('b_v4'::regclass)	 SELECT (- ('01:00:00'::time without time zone)::interval) AS x;
create table b_c5 (a int, check (a > - '5'::int + 1))	
select pg_get_constraintdef(oid) from pg_constraint where conrelid = 'b_c5'::regclass	CHECK ((a > ((- 5) + 1)))
create view b_v5 as select - '5'::int + 1 as x	
select pg_get_viewdef('b_v5'::regclass)	 SELECT ((- 5) + 1) AS x;
create table b_c6 (a int, check (a > - (- '5'::int)))	
select pg_get_constraintdef(oid) from pg_constraint where conrelid = 'b_c6'::regclass	CHECK ((a > (- (- 5))))
create view b_v6 as select - (- '5'::int) as x	
select pg_get_viewdef('b_v6'::regclass)	 SELECT (- (- 5)) AS x;
create table b_c7 (a int, check (a > - '1.5'::float8))	
select pg_get_constraintdef(oid) from pg_constraint where conrelid = 'b_c7'::regclass	CHECK (((a)::double precision > (- '1.5'::double precision)))
create view b_v7 as select - '1.5'::float8 as x	
select pg_get_viewdef('b_v7'::regclass)	 SELECT (- '1.5'::double precision) AS x;
create table c_c0 (a int, check (a > 5::int))	
select pg_get_constraintdef(oid) from pg_constraint where conrelid = 'c_c0'::regclass	CHECK ((a > 5))
create view c_v0 as select 5::int as x	
select pg_get_viewdef('c_v0'::regclass)	 SELECT 5 AS x;
create table c_c1 (a int, check (a > 1.5::numeric(4,1)))	
select pg_get_constraintdef(oid) from pg_constraint where conrelid = 'c_c1'::regclass	CHECK (((a)::numeric > 1.5::numeric(4,1)))
create view c_v1 as select 1.5::numeric(4,1) as x	
select pg_get_viewdef('c_v1'::regclass)	 SELECT 1.5::numeric(4,1) AS x;
create table c_c2 (a int, check (a > 5::bigint))	
select pg_get_constraintdef(oid) from pg_constraint where conrelid = 'c_c2'::regclass	CHECK ((a > (5)::bigint))
create view c_v2 as select 5::bigint as x	
select pg_get_viewdef('c_v2'::regclass)	 SELECT (5)::bigint AS x;
create table c_c3 (a int, check (a > 1.5::numeric))	
select pg_get_constraintdef(oid) from pg_constraint where conrelid = 'c_c3'::regclass	CHECK (((a)::numeric > 1.5))
create view c_v3 as select 1.5::numeric as x	
select pg_get_viewdef('c_v3'::regclass)	 SELECT 1.5 AS x;
create table c_c4 (a int, check (a > 5::numeric))	
select pg_get_constraintdef(oid) from pg_constraint where conrelid = 'c_c4'::regclass	CHECK (((a)::numeric > (5)::numeric))
create view c_v4 as select 5::numeric as x	
select pg_get_viewdef('c_v4'::regclass)	 SELECT (5)::numeric AS x;
create table c_c5 (a int, check (a > 5::smallint))	
select pg_get_constraintdef(oid) from pg_constraint where conrelid = 'c_c5'::regclass	CHECK ((a > (5)::smallint))
create view c_v5 as select 5::smallint as x	
select pg_get_viewdef('c_v5'::regclass)	 SELECT (5)::smallint AS x;
create table c_c6 (a int, check (a > '5'::int))	
select pg_get_constraintdef(oid) from pg_constraint where conrelid = 'c_c6'::regclass	CHECK ((a > 5))
create view c_v6 as select '5'::int as x	
select pg_get_viewdef('c_v6'::regclass)	 SELECT 5 AS x;
create table c_c7 (a int, check (a > 1.5::float8))	
select pg_get_constraintdef(oid) from pg_constraint where conrelid = 'c_c7'::regclass	CHECK (((a)::double precision > (1.5)::double precision))
create view c_v7 as select 1.5::float8 as x	
select pg_get_viewdef('c_v7'::regclass)	 SELECT (1.5)::double precision AS x;
create table c_c8 (a int, check (a > 5::int + 1))	
select pg_get_constraintdef(oid) from pg_constraint where conrelid = 'c_c8'::regclass	CHECK ((a > (5 + 1)))
create view c_v8 as select 5::int + 1 as x	
select pg_get_viewdef('c_v8'::regclass)	 SELECT (5 + 1) AS x;
create table n0 (a int, b int, check (-(a+b) > 1), check (-(-a) > 0), check (-abs(a) < 0), check (-(a::numeric) > 0), check (- a * b > 0), check (-(a*b) > 0))	
select pg_get_constraintdef(oid, true) from pg_constraint where conrelid = 'n0'::regclass order by conname	CHECK ((- (- a)) > 0)\nCHECK ((- abs(a)) < 0)\nCHECK ((- a::numeric) > 0::numeric)\nCHECK ((- (a + b)) > 1)\nCHECK (((- a) * b) > 0)\nCHECK ((- (a * b)) > 0)
create table n1 (a int, b int, check (-(a+b) > 1), check (-(-a) > 0), check (-abs(a) < 0), check (-(a::numeric) > 0), check (- a * b > 0), check (-(a*b) > 0))	
select pg_get_constraintdef(oid) from pg_constraint where conrelid = 'n1'::regclass order by conname	CHECK (((- (- a)) > 0))\nCHECK (((- abs(a)) < 0))\nCHECK (((- (a)::numeric) > (0)::numeric))\nCHECK (((- (a + b)) > 1))\nCHECK ((((- a) * b) > 0))\nCHECK (((- (a * b)) > 0))
create view nv as select -(1+2) as x, -abs(-3) as y, -(-(4)) as z, -(2)::bigint as w	
select pg_get_viewdef('nv'::regclass, true)	 SELECT - (1 + 2) AS x,\n    - abs('-3'::integer) AS y,\n    4 AS z,\n    - 2::bigint AS w;
select pg_get_viewdef('nv'::regclass)	 SELECT (- (1 + 2)) AS x,\n    (- abs('-3'::integer)) AS y,\n    4 AS z,\n    (- (2)::bigint) AS w;
create view nw as select -(-(4)) as a, -(-(-(4))) as b, -(-(1.5)) as c, -(-(9999999999)) as d, -(-(5.)) as e	
select pg_get_viewdef('nw'::regclass)	 SELECT 4 AS a,\n    '-4'::integer AS b,\n    1.5 AS c,\n    '9999999999'::bigint AS d,\n    '5'::numeric AS e;
create table nd (a int default -(-(4)), b numeric default -(-(-(2.5))))	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'nd'::regclass order by adnum	4\n'-2.5'::numeric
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
            let detail = detail.and_then(|d| d.lines().next());
            let detail = detail.map_or(String::new(), |d| format!("\\nDETAIL: {d}"));
            format!("ERROR: {code}: {primary}{detail}")
        }
    }
}

#[test]
fn minus_and_number_casts_print_as_postgres_deparses_them() {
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
