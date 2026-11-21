//! 9.2.0 — an array type may name more than one dimension, or a size in
//! any, and it is the same array type, as PostgreSQL 18.6 ignores both:
//! `numeric[][]`, `date[][]`, `int[3]`, `text[][3]`. SPG refused a cast to
//! any `T[][]` but int, bigint and text's, and a column of one but those
//! and bool's (whose `bool[][]` then took no string literal). Expected
//! values are PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn an_array_type_names_any_number_of_dimensions() {
    let mut e = Engine::new();
    for (sql, want) in [
        (
            "SELECT array[[1.5, 2], [3, 4]]::numeric[][], '{{1}}'::float8[][], '{{1}}'::smallint[][]",
            "{{1.5,2},{3,4}}|{{1}}|{{1}}",
        ),
        (
            "SELECT array[['a', 'b']]::varchar[][], array[['2020-01-01']]::date[]",
            "{{a,b}}|{{2020-01-01}}",
        ),
        (
            "SELECT array[[1, 2]]::int[][], '{1}'::int[3], '{{1}}'::int[2][2], '{{1}}'::pg_catalog.numeric[][]",
            "{{1,2}}|{1}|{{1}}|{{1}}",
        ),
        (
            "CREATE TABLE sz (a int[3], b numeric[2][2], c text[][3], d bool[][], e date[][])",
            "",
        ),
        (
            "INSERT INTO sz VALUES ('{1}', '{{1.5,2},{3,4}}', '{{x}}', '{{t},{f}}', '{{2020-01-01}}')",
            "",
        ),
        (
            "SELECT a, b, c, d, e, b[2][1], array_dims(b), pg_typeof(d) FROM sz",
            "{1}|{{1.5,2},{3,4}}|{{x}}|{{t},{f}}|{{2020-01-01}}|3|[1:2][1:2]|boolean[]",
        ),
        (
            "SELECT string_agg(format_type(atttypid, atttypmod), ',' ORDER BY attnum) FROM pg_attribute WHERE attrelid = 'sz'::regclass AND attnum > 0",
            "integer[],numeric[],text[],boolean[],date[]",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
