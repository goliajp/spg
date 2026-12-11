//! A bound of a built-in range or multirange is of the range's element
//! type: `lower(int4range(1, 3)) + 1` is integer arithmetic, not
//! `text + integer`, for every built-in range and multirange, on a value
//! or a column, and an empty or unbounded side is a NULL of that type.
//! `range_merge` keeps the range type. The answers are PostgreSQL 18.6's.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL's answer: its rows, columns joined by `|`
/// and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
select lower(int4range(1,3)) + 1, pg_typeof(lower(int4range(1,3)))	2|integer
select upper(int4range(1,3)) + 1, pg_typeof(upper(int4range(1,3)))	4|integer
select lower(int8range(1,3)) + 1, pg_typeof(upper(int8range(1,3)))	2|bigint
select lower(numrange(1.5,3)) + 1, pg_typeof(upper(numrange(1.5,3)))	2.5|numeric
select lower(daterange('2020-01-01','2020-02-01')) + 1, pg_typeof(upper(daterange('2020-01-01','2020-02-01')))	2020-01-02|date
select lower(tsrange('2020-01-01','2020-02-01')) + interval '1 day', pg_typeof(upper(tsrange('2020-01-01','2020-02-01')))	2020-01-02 00:00:00|timestamp without time zone
select pg_typeof(lower(tstzrange('2020-01-01','2020-02-01'))), pg_typeof(upper(tstzrange('2020-01-01','2020-02-01')))	timestamp with time zone|timestamp with time zone
select lower(int4multirange(int4range(1,3), int4range(5,7))) + 1, upper(int4multirange(int4range(1,3), int4range(5,7))) + 1, pg_typeof(lower(int4multirange(int4range(1,3))))	2|8|integer
select pg_typeof(lower(int8multirange(int8range(1,3)))), pg_typeof(upper(nummultirange(numrange(1,3)))), pg_typeof(lower(datemultirange(daterange('2020-01-01','2020-02-01')))), pg_typeof(lower(tsmultirange(tsrange('2020-01-01','2020-02-01')))), pg_typeof(upper(tstzmultirange(tstzrange('2020-01-01','2020-02-01'))))	bigint|numeric|date|timestamp without time zone|timestamp with time zone
select pg_typeof(range_merge(int4range(1,2), int4range(5,7))), pg_typeof(range_merge(int4multirange(int4range(1,3), int4range(5,7)))), range_merge(int4range(1,2), int4range(5,7))	int4range|int4range|[1,7)
select lower(int4range(1,1)) is null, pg_typeof(lower(int4range(1,1))), upper(int4range(1,null)) is null, pg_typeof(upper(int4range(1,null))), lower(int4range(1,1)) + 1	t|integer|t|integer|
select lower('empty'::int4range) + 1, upper('[1,)'::int8range) + 1, lower(int4multirange()) + 1, pg_typeof(lower(int4multirange()))	|||integer
create table tr (a int4range, b int8range, n numrange, d daterange, t tsrange, z tstzrange, m int4multirange)	
insert into tr values (int4range(1,3), int8range(10,20), numrange(1.5,2.5), daterange('2020-01-01','2020-02-01'), tsrange('2020-01-01','2020-02-01'), tstzrange('2020-01-01','2020-02-01'), int4multirange(int4range(1,3)))	
select lower(a) + 1, upper(b) + 1, lower(n) + 1, upper(d) - 1, lower(t) + interval '1 hour', upper(m) * 2 from tr	2|21|2.5|2020-01-31|2020-01-01 01:00:00|6
select pg_typeof(lower(a)), pg_typeof(upper(b)), pg_typeof(lower(n)), pg_typeof(upper(d)), pg_typeof(lower(t)), pg_typeof(upper(z)), pg_typeof(lower(m)) from tr	integer|bigint|numeric|date|timestamp without time zone|timestamp with time zone|integer
select pg_typeof(NULL::int4range)::oid, pg_typeof(NULL::int8range)::oid, pg_typeof(NULL::int4multirange)::oid	3904|3926|4451
select pg_typeof(int4range(1,2))::oid, pg_typeof(lower(int4range(1,3)))::oid	3904|23
select lower(int4range(1,3)) = 1, upper(int4range(1,3)) > 2	t|t
select 'x' || lower(int4range(1,3))	x1
select lower(lower(int4range(1,3)))	ERROR: 42883: function lower(integer) does not exist
"#;

fn answer(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => (rows.iter())
            .map(|r| {
                (r.values.iter())
                    .map(|v| match v {
                        spg_storage::Value::Null => String::new(),
                        spg_storage::Value::Bool(b) => String::from(if *b { "t" } else { "f" }),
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
            let (primary, _, _) = spg_engine::sqlstate::split_detail_and_hint(&msg);
            let primary = spg_engine::sqlstate::without_table_suffix(&code, primary);
            format!("ERROR: {code}: {primary}")
        }
    }
}

#[test]
fn a_range_bound_is_of_the_element_type() {
    let mut e = Engine::new();
    e.declare_database_collation("en_US.UTF-8").unwrap();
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
