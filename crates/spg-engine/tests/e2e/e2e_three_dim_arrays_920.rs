//! 9.2.0 — an array of three dimensions or more: `ARRAY[[[1]]]`, an
//! `array_agg` or `ARRAY[...]` of matrices, and a `'{{{1}}}'::int[]` or
//! `::bigint[]` cast keep every dimension, as PostgreSQL 18.6 does. SPG
//! answered `ARRAY[[[1]]]` with the one-dimensional `{"{{1}}"}` and refused
//! the casts as malformed. Expected values are PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn an_array_keeps_its_third_dimension() {
    let mut e = Engine::new();
    for (sql, want) in [
        (
            r#"select array[[[1]]], array[[[1,2],[3,4]],[[5,6],[7,8]]]"#,
            r#"{{{1}}}|{{{1,2},{3,4}},{{5,6},{7,8}}}"#,
        ),
        (
            r#"select array[[[1.5]]], array[[['a']]], array[[[true]]]"#,
            r#"{{{1.5}}}|{{{a}}}|{{{t}}}"#,
        ),
        (
            r#"select '{{{1}}}'::int[], '{{{9999999999}}}'::bigint[], '{{{1,2},{3,4}}}'::numeric[]"#,
            r#"{{{1}}}|{{{9999999999}}}|{{{1,2},{3,4}}}"#,
        ),
        (
            r#"select array_dims(array[[[1,2]],[[3,4]]]), array_ndims('{{{1}}}'::int[]), (array[[[1,2],[3,4]],[[5,6],[7,8]]])[2][1][2]"#,
            r#"[1:2][1:1][1:2]|3|6"#,
        ),
        (
            r#"select array[array[array[1,2]],array[array[3,4]]]"#,
            r#"{{{1,2}},{{3,4}}}"#,
        ),
        (
            r#"select array_agg(x) from (values ('{{1,2}}'::int[]), ('{{3,4}}'::int[])) v(x)"#,
            r#"{{{1,2}},{{3,4}}}"#,
        ),
        (
            r#"select array_agg(x) from (values (array[[true]]), (array[[false]])) v(x)"#,
            r#"{{{t}},{{f}}}"#,
        ),
        (
            r#"SELECT array[array[1,2], array[3]]"#,
            r#"ERROR:  2202E: multidimensional arrays must have array expressions with matching dimensions"#,
        ),
        (
            r#"SELECT array[array[[1,2]], array[[3]]]"#,
            r#"ERROR:  2202E: multidimensional arrays must have array expressions with matching dimensions"#,
        ),
        (
            r#"SELECT '{{{1}},{{2,3}}}'::int[]"#,
            r#"ERROR:  22P02: malformed array literal: "{{{1}},{{2,3}}}"
DETAIL:  Multidimensional arrays must have sub-arrays with matching dimensions."#,
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
