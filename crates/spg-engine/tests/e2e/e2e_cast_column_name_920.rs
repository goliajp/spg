//! 9.2.0 — a cast names its column for the type, as PostgreSQL 18.6 does:
//! without the length, the precision or an interval's fields, and an array
//! for its element type. They were part of the name (`numeric(5,2)`,
//! `varchar(3)_array`, `_int4`).

use spg_engine::{Engine, QueryResult};

#[test]
fn a_cast_names_its_column_for_the_type_alone() {
    let mut e = Engine::new();
    for sql in [
        "CREATE SCHEMA hs",
        "CREATE TYPE hdm AS ENUM ('x')",
        "CREATE TYPE hs.e2 AS ENUM ('y')",
        "CREATE DOMAIN hdd AS int",
    ] {
        e.execute(sql).unwrap();
    }
    for (sql, want) in [
        (
            "SELECT 1::numeric(5,2), cast(1 AS decimal(5,2)), 'a'::varchar(3), 'a'::char(3), \
             'a'::char, 'a'::\"char\", '1 day'::interval day, '1 day'::interval(2), '1'::bit(1), \
             '1'::bit varying(3)",
            "numeric numeric varchar bpchar bpchar char interval interval bit varbit",
        ),
        (
            "SELECT '10:00'::time(3), '10:00'::timetz(3), '2024-01-01'::timestamptz(3), \
             '2024-01-01'::timestamp(0), 1::float, 1::real, (1 + 1)::numeric(4,1)",
            "time timetz timestamptz timestamp float8 float4 numeric",
        ),
        (
            "SELECT '{1}'::numeric(5,2)[], '{a}'::varchar(3)[], '{1}'::int[], '{{1}}'::bigint[][], \
             '{a}'::text[], '{t}'::bool[], '{1}'::real[], '{a}'::char(3)[], '{1 day}'::interval[]",
            "numeric varchar int4 int8 text bool float4 bpchar interval",
        ),
        (
            "SELECT 'x'::hdm, '{x}'::hdm[], 'y'::hs.e2, '{y}'::hs.e2[], 1::hdd, '{1}'::hdd[]",
            "hdm hdm e2 e2 hdd hdd",
        ),
    ] {
        let QueryResult::Rows { columns, .. } = e.execute(sql).unwrap() else {
            panic!("{sql}");
        };
        let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names.join(" "), want, "{sql}");
    }
}
