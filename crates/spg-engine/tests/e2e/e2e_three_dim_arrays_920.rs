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

#[test]
fn values_assign_nested_arrays_with_their_element_types() {
    let mut e = Engine::new();
    for (sql, want) in [
        (
            "create table nested(a text[], b varchar(3)[], c char(3)[])",
            "",
        ),
        (
            "insert into nested values (array[[['a']]], array[[['b']]], array[[['c']]])",
            "",
        ),
        (
            "select a, array_ndims(a), b, array_ndims(b), c, array_ndims(c) from nested",
            r#"{{{a}}}|3|{{{b}}}|3|{{{"c  "}}}|3"#,
        ),
        ("select a[1:1][1:1][1:1] from nested", "{{{a}}}"),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}

#[test]
fn containment_uses_the_elements_of_a_nested_array() {
    let mut e = Engine::new();
    assert_eq!(
        run(
            &mut e,
            "select array[[['a',null]]] @> array['a'], array['a'] <@ array[[['a']]], array[[['a']]] @> array['missing']"
        ),
        "t|t|f"
    );
}

#[test]
fn array_json_keeps_every_level() {
    let mut e = Engine::new();
    let sql = "select to_json(array[[['a',null],['c','d']],[['e','f'],['g','h']]])";
    assert_eq!(
        run(&mut e, sql),
        r#"[[["a",null],["c","d"]],[["e","f"],["g","h"]]]"#
    );
}

#[test]
fn precision_applies_to_nested_temporal_elements() {
    let mut e = Engine::new();
    for (sql, want) in [
        ("create table timed(a timestamp(2)[])", ""),
        (
            "insert into timed values (array[[[timestamp '2024-01-01 01:02:03.456',null,'infinity']]])",
            "",
        ),
        (
            "select a, array_ndims(a) from timed",
            r#"{{{"2024-01-01 01:02:03.46",NULL,infinity}}}|3"#,
        ),
        (
            "select array[[[timestamp '2024-01-01 01:02:03.456']]]::timestamp(2)[]",
            r#"{{{"2024-01-01 01:02:03.46"}}}"#,
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}

#[test]
fn empty_braces_have_no_dimensions() {
    let mut e = Engine::new();
    assert_eq!(
        run(
            &mut e,
            "select '{{}}'::int[], '{{},{}}'::bigint[], '{{{}}}'::int[], array_ndims('{{}}'::int[])"
        ),
        "{}|{}|{}|"
    );
}

#[test]
fn array_validation_reads_shape_and_elements() {
    let mut e = Engine::new();
    assert_eq!(
        run(
            &mut e,
            "select pg_input_is_valid('{a','text[]'), pg_input_is_valid('{a}','text[]'), pg_input_is_valid('{x}','integer[]'), pg_input_is_valid('{{{1}}}','integer[]')"
        ),
        "f|t|f|t"
    );
}

#[test]
fn array_rank_cannot_exceed_six() {
    let mut e = Engine::new();
    for (sql, want) in [
        ("select array_ndims(array[[[[[['a']]]]]])", "6"),
        (
            "select array[[[[[[['a']]]]]]]",
            "ERROR:  54000: number of array dimensions (7) exceeds the maximum allowed (6)",
        ),
        (
            "select '{{{{{{{1}}}}}}}'::int[]",
            "ERROR:  54000: number of array dimensions exceeds the maximum allowed (6)",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
