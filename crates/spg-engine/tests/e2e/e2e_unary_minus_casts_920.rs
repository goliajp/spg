//! 9.2.0 — unary minus as PostgreSQL 18.6 resolves it. A time is negated
//! as the interval it implicitly casts to (`- '12:00'::time` is
//! `-12:00:00`), in a value, its type and a view's or index's text; SPG
//! refused it. A minus over a cast in an INSERT or a default reads the cast
//! first, so `-32768::int2` is out of range; a default of `- '5'::int`
//! failed outright.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
select - '12:00'::time, pg_typeof(- '12:00'::time)	-12:00:00|interval
select - '12:00:01.5'::time, pg_typeof(- '12:00:01.5'::time)	-12:00:01.5|interval
select - '00:00'::time, pg_typeof(- '00:00'::time)	00:00:00|interval
select - '12:00+09'::timetz, pg_typeof(- '12:00+09'::timetz)	ERROR: 42883: operator does not exist: - time with time zone
select - '1'::oid, pg_typeof(- '1'::oid)	ERROR: 42883: operator does not exist: - oid
select - '1'::xid, pg_typeof(- '1'::xid)	ERROR: 42883: operator does not exist: - xid
select - 1::"char", pg_typeof(- 1::"char")	ERROR: 42883: operator does not exist: - "char"
select - '2020-01-01'::date, pg_typeof(- '2020-01-01'::date)	ERROR: 42883: operator does not exist: - date
select - '2020-01-01'::timestamp, pg_typeof(- '2020-01-01'::timestamp)	ERROR: 42883: operator does not exist: - timestamp without time zone
select - '1'::int2, pg_typeof(- '1'::int2)	-1|smallint
select - '1.5'::float4, pg_typeof(- '1.5'::float4)	-1.5|real
select - 'a'::name, pg_typeof(- 'a'::name)	ERROR: 42883: operator does not exist: - name
select - '1'::varchar, pg_typeof(- '1'::varchar)	ERROR: 42883: operator does not exist: - character varying
select - '1 day'::interval, pg_typeof(- '1 day'::interval)	-1 days|interval
select - '1'::cid, pg_typeof(- '1'::cid)	ERROR: 42883: operator does not exist: - cid
select - '1'::regclass, pg_typeof(- '1'::regclass)	ERROR: 42883: operator does not exist: - regclass
create table ut (t time)	
insert into ut values ('01:02:03')	
select -t, pg_typeof(-t) from ut	-01:02:03|interval
select -t from ut where false	
select -t + '1 hour'::interval, (-t)::text from ut	-00:02:03|-01:02:03
create view uv as select -t as n from ut	
select pg_get_viewdef('uv')	 SELECT (- (t)::interval) AS n\n   FROM ut;
select pg_typeof(n) from uv	interval
select atttypid::regtype from pg_attribute where attrelid = 'uv'::regclass and attnum = 1	interval
select data_type from information_schema.columns where table_name = 'uv'	interval
create table uc (t time, check (- t < '1 hour'::interval))	
select pg_get_constraintdef(oid) from pg_constraint where conrelid = 'uc'::regclass	CHECK (((- (t)::interval) < '01:00:00'::interval))
insert into uc values ('00:30')	
insert into uc values ('-01:00')	ERROR: 22007: invalid input syntax for type time: "-01:00"
create index uc_neg on uc ((-t))	
select pg_get_indexdef('uc_neg'::regclass)	CREATE INDEX uc_neg ON public.uc USING btree (((- (t)::interval)))
select -2147483648::int	ERROR: 22003: integer out of range
select -32768::int2	ERROR: 22003: smallint out of range
create table q (a int, b int2, c interval default - '1 day'::interval, d int default - '5'::int, e numeric default -1.5::numeric(4,1), f interval default -'01:00'::time)	
insert into q (a, b) values (-2147483648::int, 0)	ERROR: 22003: integer out of range
insert into q (a, b) values (0, -32768::int2)	ERROR: 22003: smallint out of range
insert into q (a, b) values (-2147483647::int, -32767::int2)	
insert into q (a, b) values (- '5'::int, - '6'::int2)	
select * from q	-2147483647|-32767|-1 days|-5|-1.5|-01:00:00\n-5|-6|-1 days|-5|-1.5|-01:00:00
select - row(1, 2)	ERROR: 42883: operator does not exist: - record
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
            format!("ERROR: {code}: {}", msg.lines().next().unwrap_or(""))
        }
    }
}

#[test]
fn unary_minus_resolves_as_postgres_does() {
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
