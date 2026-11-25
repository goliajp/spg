//! 9.2.0 — a function in FROM is PostgreSQL's Function Scan on it in
//! EXPLAIN, JSON_TABLE and XMLTABLE a Table Function Scan, named by the
//! function as written whatever SPG runs it as, with PostgreSQL 18.6's
//! estimate: rows counted from generate_series's and unnest's constant
//! arguments (the clock read as the statement reads it), `pg_proc.prorows`
//! otherwise, a hundredth of a unit apiece after what evaluating the
//! arguments costs.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_function_in_from_is_a_function_scan() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "explain (costs off) select * from xmltable('/r/e' passing '<r><e>1</e></r>'::xml columns v int path '.')",
                "ERROR:  42601: syntax error at or near \"::\"",
            ),
            (
                "explain (costs off) select * from json_table('[1,2]'::jsonb, '$[*]' columns (v int path '$'))",
                "Table Function Scan on \"json_table\"",
            ),
            (
                "explain (costs off) select * from generate_series(1, 3)",
                "Function Scan on generate_series",
            ),
            (
                "explain (costs off) select * from unnest(array[1,2])",
                "Function Scan on unnest",
            ),
            (
                "explain (costs off) select * from jsonb_to_recordset('[{\"a\":1}]') as x(a int)",
                "Function Scan on jsonb_to_recordset x",
            ),
            (
                "explain (costs off) select * from xmltable('/r/e' passing ('<r><e>1</e></r>'::xml) columns v int path '.')",
                "Table Function Scan on \"xmltable\"",
            ),
            (
                "explain (costs off) select * from jsonb_array_elements('[1]')",
                "Function Scan on jsonb_array_elements",
            ),
            (
                "explain (costs off) select * from jsonb_array_elements_text('[1]') e",
                "Function Scan on jsonb_array_elements_text e",
            ),
            (
                "explain (costs off) select * from jsonb_each('{\"a\":1}')",
                "Function Scan on jsonb_each",
            ),
            (
                "explain (costs off) select * from jsonb_object_keys('{\"a\":1}')",
                "Function Scan on jsonb_object_keys",
            ),
            (
                "explain (costs off) select * from regexp_matches('abc', 'b')",
                "Function Scan on regexp_matches",
            ),
            (
                "explain (costs off) select * from regexp_split_to_table('a,b', ',')",
                "Function Scan on regexp_split_to_table",
            ),
            (
                "explain (costs off) select * from string_to_table('a,b', ',')",
                "Function Scan on string_to_table",
            ),
            (
                "explain (costs off) select * from generate_subscripts(array[1,2], 1)",
                "Function Scan on generate_subscripts",
            ),
            (
                "explain (costs off) select * from unnest(array[1,2], array['a','b'])",
                "Function Scan on unnest",
            ),
            (
                "explain (costs off) select * from jsonb_to_record('{\"a\":1}') as x(a int)",
                "Function Scan on jsonb_to_record x",
            ),
            (
                "explain (costs off) select * from jsonb_path_query('[1,2]', '$[*]')",
                "Function Scan on jsonb_path_query",
            ),
            (
                "explain (costs off) select * from generate_series(1, 3) with ordinality as g(v, n)",
                "Function Scan on generate_series g",
            ),
            (
                "explain (costs off) select * from generate_series(1, 3) g where g > 1",
                "Function Scan on generate_series g\n  Filter: (g > 1)",
            ),
            (
                "explain (costs off) select * from pg_options_to_table(array['a=1'])",
                "Function Scan on pg_options_to_table",
            ),
            (
                "create function sf() returns setof int language sql as 'select 1'",
                "",
            ),
            (
                "explain (costs off) select * from sf()",
                "Function Scan on sf",
            ),
            (
                "explain (costs off) select * from rows from (generate_series(1,2), unnest(array[1]))",
                "Function Scan on generate_series",
            ),
            (
                "explain (costs off) select * from json_table('[1,2]'::jsonb, '$[*]' columns (v int path '$')) jt",
                "Table Function Scan on \"json_table\" jt",
            ),
        ],
    );
}

#[test]
fn a_function_scan_is_estimated_as_on_pg() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "explain select * from generate_series(1,10,2)",
                "Function Scan on generate_series  (cost=0.00..0.05 rows=5 width=4)",
            ),
            (
                "explain select * from unnest(array[1,2,3])",
                "Function Scan on unnest  (cost=0.00..0.03 rows=3 width=4)",
            ),
            (
                "explain select * from unnest('{1,2}'::int[])",
                "Function Scan on unnest  (cost=0.00..0.02 rows=2 width=4)",
            ),
            (
                "explain select * from generate_series(1.5, 3)",
                "Function Scan on generate_series  (cost=0.00..0.02 rows=2 width=32)",
            ),
            (
                "explain select * from jsonb_to_recordset('[]') as x(a int)",
                "Function Scan on jsonb_to_recordset x  (cost=0.00..1.00 rows=100 width=4)",
            ),
            (
                "explain select * from regexp_matches('a','b')",
                "Function Scan on regexp_matches  (cost=0.00..0.01 rows=1 width=32)",
            ),
            (
                "explain select * from json_table('[1]'::jsonb, '$[*]' columns (v int path '$'))",
                "Table Function Scan on \"json_table\"  (cost=0.01..1.00 rows=100 width=4)",
            ),
            (
                "explain select * from generate_series(now(), now() + interval '1 day', interval '1 hour')",
                "Function Scan on generate_series  (cost=0.01..0.26 rows=25 width=8)",
            ),
            (
                "explain select * from generate_series(1, 3) g",
                "Function Scan on generate_series g  (cost=0.00..0.03 rows=3 width=4)",
            ),
            (
                "explain select * from jsonb_array_elements('[1]')",
                "Function Scan on jsonb_array_elements  (cost=0.00..1.00 rows=100 width=32)",
            ),
            (
                "explain select * from generate_series(5, 1)",
                "Function Scan on generate_series  (cost=0.00..0.01 rows=1 width=4)",
            ),
            (
                "explain select * from jsonb_each('{\"a\":1}')",
                "Function Scan on jsonb_each  (cost=0.00..1.00 rows=100 width=64)",
            ),
            (
                "explain select * from generate_series('2020-01-01'::timestamp, '2020-01-02'::timestamp, '1 hour'::interval)",
                "Function Scan on generate_series  (cost=0.00..0.25 rows=25 width=8)",
            ),
            (
                "explain select * from generate_series(now(), now() + interval '1 day', '1 hour'::interval)",
                "Function Scan on generate_series  (cost=0.01..0.26 rows=25 width=8)",
            ),
            (
                "explain select * from generate_series(now(), now() + interval '1 day', interval '1 hour')",
                "Function Scan on generate_series  (cost=0.01..0.26 rows=25 width=8)",
            ),
            ("select pg_typeof(interval '1 hour')", "interval"),
        ],
    );
}

/// A join's conditions name each column by the FROM item it reads, an
/// equality's outer side first; the plan's shape aside (PostgreSQL picks a
/// Merge Join over these empty tables).
#[test]
fn a_join_condition_names_each_columns_item() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "create table tj (id int, a int)");
    ok(&mut s, "create table tk (kid int, b int)");
    for (sql, want) in [
        ("select * from tj join tk on kid = id", "(tj.id = tk.kid)"),
        (
            "select * from tj join tk on kid = id where a < b",
            "(tj.id = tk.kid)|(tj.a < tk.b)",
        ),
        (
            "select * from tj join tk on tk.kid = tj.id",
            "(tj.id = tk.kid)",
        ),
        ("select * from tj join tk on a < b", "(tj.a < tk.b)"),
        (
            "select * from tj join generate_series(1, 3) g on g = tj.id",
            "(tj.id = g.g)",
        ),
        (
            "select * from tj join unnest(array[1,2]) u on u > a",
            "(u.u > tj.a)",
        ),
    ] {
        let plan = ok(&mut s, &format!("explain (costs off) {sql}"));
        let conds: Vec<&str> = plan
            .iter()
            .filter_map(|l| {
                l.split_once("Cond: ")
                    .or_else(|| l.split_once("Join Filter: "))
            })
            .map(|(_, c)| c)
            .collect();
        assert_eq!(conds.join("|"), want, "{sql}");
    }
}
