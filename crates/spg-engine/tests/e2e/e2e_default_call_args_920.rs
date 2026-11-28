//! 9.2.0 — a call in a column default or a CHECK with constant arguments
//! reads back as PostgreSQL 18.6 prints it: each constant converted to the
//! parameter type of the overload the call reaches (`int8range((1)::bigint,
//! (2)::bigint)`, `power((2)::double precision, (3)::double precision)`),
//! a range type of the database's taking its subtype, and GREATEST in
//! capitals. A default wrote its arguments as given. The answers are
//! PostgreSQL's.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL's answer: its rows, columns joined by `|`
/// and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
CREATE TYPE rv7 AS RANGE (subtype = int8)	
CREATE TYPE rv8 AS RANGE (subtype = numeric)	
CREATE TABLE tb (a int8range DEFAULT int8range(1, 2), b numrange DEFAULT numrange(1, 2.5), c numrange DEFAULT numrange(-1, 2), d rv7 DEFAULT rv7(1, 2), e rv8 DEFAULT rv8(1, 2.5), f numeric DEFAULT round(2.567, 1), g float8 DEFAULT power(2, 3), h bigint DEFAULT abs(-5), i text DEFAULT repeat('x', 3), j numeric DEFAULT round(2), k int8range DEFAULT int8range(1, 2, '[]'), l bigint DEFAULT greatest(1, 2), m tsrange DEFAULT tsrange('2020-01-01', '2020-02-01'))	
SELECT attname, pg_get_expr(adbin, adrelid) FROM pg_attrdef JOIN pg_attribute ON attrelid = adrelid AND attnum = adnum WHERE adrelid = 'tb'::regclass ORDER BY adnum	a|int8range((1)::bigint, (2)::bigint)\nb|numrange((1)::numeric, 2.5)\nc|numrange(('-1'::integer)::numeric, (2)::numeric)\nd|rv7((1)::bigint, (2)::bigint)\ne|rv8((1)::numeric, 2.5)\nf|round(2.567, 1)\ng|power((2)::double precision, (3)::double precision)\nh|abs('-5'::integer)\ni|repeat('x'::text, 3)\nj|round((2)::double precision)\nk|int8range((1)::bigint, (2)::bigint, '[]'::text)\nl|GREATEST(1, 2)\nm|tsrange('2020-01-01 00:00:00'::timestamp without time zone, '2020-02-01 00:00:00'::timestamp without time zone)
CREATE TABLE tc (a int8range, b numrange, f numeric, g float8, h bigint, j numeric, CHECK (a <> int8range(1, 2)), CHECK (b <> numrange(1, 2.5)), CHECK (f <> round(2.567, 1)), CHECK (g <> power(2, 3)), CHECK (h <> abs(-5)), CHECK (j <> round(2)))	
SELECT pg_get_constraintdef(oid) FROM pg_constraint WHERE conrelid = 'tc'::regclass ORDER BY conname	CHECK ((a <> int8range((1)::bigint, (2)::bigint)))\nCHECK ((b <> numrange((1)::numeric, 2.5)))\nCHECK ((f <> round(2.567, 1)))\nCHECK ((g <> power((2)::double precision, (3)::double precision)))\nCHECK ((h <> abs('-5'::integer)))\nCHECK (((j)::double precision <> round((2)::double precision)))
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
fn a_calls_constant_arguments_read_back_typed() {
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
