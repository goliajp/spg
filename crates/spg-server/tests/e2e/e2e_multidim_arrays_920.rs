//! An array of any element type may have more than one dimension, as on
//! PostgreSQL 18.6: `'{{1.5},{2}}'::numeric[]`, a two-dimensional value in
//! a `date[]` column, `array_agg` over arrays and `ARRAY[ARRAY[…]]` keep
//! the element type, and subscripts, the dimension functions, comparison,
//! ordering, `unnest` and the binary format read every dimension. SPG
//! refused the text as malformed and stacked arrays into `text[]`.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{across_restarts, start};
use crate::e2e_pg_extended::{
    read_until_ready, send_bind_binary_results, send_execute, send_parse, send_sync,
};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};
use std::fmt::Write as _;

const VALUES: &[(&str, &str)] = &[
    (
        "select '{{1.5},{2}}'::numeric[], '{{\"a b\",c},{\"d\\\"e\",NULL}}'::varchar[], \
         '[0:1][2:3]={{1,2},{3,4}}'::numeric[], '{{{1}},{{2}}}'::numeric[], '{{},{}}'::numeric[]",
        "{{1.5},{2}}|{{\"a b\",c},{\"d\\\"e\",NULL}}|[0:1][2:3]={{1,2},{3,4}}|{{{1}},{{2}}}|{}",
    ),
    (
        "select array_dims(a), array_ndims(a), array_lower(a, 2), array_upper(a, 2), \
         array_length(a, 2), array_length(a, 3), cardinality(a), a[1][3], a[0][2], a[1], \
         array_dims('{{},{}}'::numeric[]) from (select '[0:1][2:3]={{1,2},{3,4}}'::numeric[] a) s",
        "[0:1][2:3]|2|2|3|2|NULL|4|4|1|NULL|NULL",
    ),
    (
        "select '{{1,2},{3,4}}'::numeric[] = '{1,2,3,4}'::numeric[], \
         '{{1,2},{3,4}}'::numeric[] > '{1,2,3,4}'::numeric[], \
         '{{1,2}}'::numeric[] < '{{1},{2}}'::numeric[], \
         '[0:1][1:2]={{1,2},{3,4}}'::numeric[] < '{{1,2},{3,4}}'::numeric[], \
         '{{1,NULL}}'::numeric[] = '{{1,NULL}}'::numeric[]",
        "f|t|t|t|t",
    ),
    (
        "select array[array['2024-01-01'::date, '2024-01-02'], array['2024-02-01'::date, '2024-02-02']], \
         pg_typeof(array[array[1.5::numeric], array[2]]), array['{}'::int[], '{}'], \
         array[null::numeric[]], array_to_string('{{1.5,2},{3,NULL}}'::numeric[], ',', '*')",
        "{{2024-01-01,2024-01-02},{2024-02-01,2024-02-02}}|numeric[]|{}|{}|1.5,2,3,*",
    ),
    (
        "select '{{1,2}}'::numeric[] || '{3,4}'::numeric[], '{3,4}'::numeric[] || '{{1,2}}'::numeric[], \
         array_cat('{{1,2}}'::numeric[], '{{3,4}}'::numeric[]), \
         '[0:0][1:2]={{1,2}}'::numeric[] || '{{3,4}}'::numeric[], '{}'::numeric[] || '{{1,2}}'::numeric[], \
         array[[1,2]] || array[3,4]",
        "{{1,2},{3,4}}|{{3,4},{1,2}}|{{1,2},{3,4}}|[0:1][1:2]={{1,2},{3,4}}|{{1,2}}|{{1,2},{3,4}}",
    ),
    (
        "select array[[1,2],[3,4]]::int[], (array[[1,2],[3,4]]::int[])[2][1], \
         pg_typeof(array[[1,2]]::bigint[]), array[['a']]::varchar[]",
        "{{1,2},{3,4}}|3|bigint[]|{{a}}",
    ),
];

#[test]
fn a_multidimensional_array_of_any_type_reads_and_answers() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for (sql, want) in VALUES {
        assert_eq!(ok(&mut s, sql), [*want], "{sql}");
    }
    assert_eq!(
        ok(&mut s, "select unnest('{{1.5,2},{3,4}}'::numeric[])"),
        ["1.5", "2", "3", "4"]
    );
    for (sql, want) in [
        (
            "select '{{1.5},{2,3}}'::numeric[]",
            "Multidimensional arrays must have sub-arrays with matching dimensions.",
        ),
        (
            "select '[1:2][1:3]={{1,2},{3,4}}'::numeric[]",
            "Specified array dimensions do not match array contents.",
        ),
        (
            "select array['{1}'::int[], null]",
            "multidimensional arrays must have array expressions with matching dimensions",
        ),
        (
            "select array_agg(x) from (values (null::date[])) v(x)",
            "cannot accumulate null arrays",
        ),
        (
            "select '[1:2][1:2]={{1,2,3,4}}'::numeric[]",
            "Specified array dimensions do not match array contents.",
        ),
        (
            "select '[0:0][5:6]={{1,2}}'::numeric[] || '{{3,4}}'::numeric[]",
            "Arrays with differing element dimensions are not compatible for concatenation.",
        ),
        (
            "select '{{1,2}}'::numeric[] || '{3,4,5}'::numeric[]",
            "Arrays with differing dimensions are not compatible for concatenation.",
        ),
    ] {
        let (e, detail) = err_detail(&mut s, sql);
        assert!(
            e.ends_with(want) || detail == *want,
            "{sql}: {e} / {detail}"
        );
    }
}

#[test]
fn a_column_stacks_orders_and_keeps_its_dimensions() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "create table ad (g int, d date[], n numeric[], i int[])",
        "insert into ad values (1, '{2024-01-01,2024-01-02}', '{1.5,2}', '{{1},{2}}'), \
         (1, '{2024-02-01,2024-02-02}', '{3,4.25}', '[0:1]={5,6}'), (2, '{{2024-03-01}}', '{{2,1}}', null), \
         (3, null, '{1.5}', null), (3, null, '{{1.5,2}}', null)",
    ] {
        ok(&mut s, sql);
    }
    let child = across_restarts(&dir, child, |s| {
        assert_eq!(
            ok(
                s,
                "select pg_typeof(array_agg(d)), array_agg(d), array_agg(n), array(select n from ad where g = 1) \
                 from ad where g = 1"
            ),
            [
                "date[]|{{2024-01-01,2024-01-02},{2024-02-01,2024-02-02}}|{{1.5,2},{3,4.25}}|{{1.5,2},{3,4.25}}"
            ]
        );
        assert_eq!(
            ok(
                s,
                "select d, d[1][1], pg_typeof(d[1][1]), i[2][1] + 1, array_dims(i) from ad where g = 2 or i is not null order by g, n"
            ),
            [
                "{2024-01-01,2024-01-02}|NULL|date|3|[1:2][1:1]",
                "{2024-02-01,2024-02-02}|NULL|date|NULL|[0:1]",
                "{{2024-03-01}}|2024-03-01|date|NULL|NULL",
            ]
        );
        assert_eq!(
            ok(s, "select array_agg(n order by g, n) from ad where g = 2"),
            ["{{{2,1}}}"]
        );
        assert_eq!(
            ok(s, "select string_agg(n::text, ' ' order by n) from ad"),
            ["{1.5} {1.5,2} {{1.5,2}} {{2,1}} {3,4.25}"]
        );
        // a two-dimensional int[] value is stored and compares with one built in the query
        assert_eq!(
            ok(
                s,
                "select i, i = array[[1],[2]], i[2][1] from ad where g = 1 and n = '{1.5,2}'"
            ),
            ["{{1},{2}}|t|2"]
        );
        // a client is told the column is date[] (1182), as PostgreSQL tells it
        assert_eq!(
            crate::e2e_array_type_oids_v7400::column_type_oids(
                s,
                "select array_agg(d) from ad where g = 1"
            ),
            [1182]
        );
        // fewer elements, then fewer dimensions, sort first
        assert_eq!(
            ok(s, "select n from ad order by n"),
            ["{1.5}", "{1.5,2}", "{{1.5,2}}", "{{2,1}}", "{3,4.25}"]
        );
    });
    drop(crate::common::ChildGuard(child));
}

/// PostgreSQL's `array_send` of each value, which the binary format is.
#[test]
fn the_binary_format_writes_every_dimension() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    send_parse(
        &mut s,
        "",
        "select '[0:1][1:2]={{1,2},{3,4}}'::int[], '{{2024-01-01},{2024-01-02}}'::date[], \
         '[0:1]={5,6}'::int[]",
    );
    send_bind_binary_results(&mut s, "", "");
    send_execute(&mut s, "");
    send_sync(&mut s);
    let msgs = read_until_ready(&mut s);
    let row = &msgs.iter().find(|m| m.ty == b'D').expect("a row").body;
    let mut cells = Vec::new();
    let mut at = 2;
    for _ in 0..u16::from_be_bytes([row[0], row[1]]) {
        let len = i32::from_be_bytes(row[at..at + 4].try_into().unwrap()) as usize;
        let hex = row[at + 4..at + 4 + len]
            .iter()
            .fold(String::new(), |mut h, b| {
                let _ = write!(h, "{b:02x}");
                h
            });
        cells.push(hex);
        at += 4 + len;
    }
    assert_eq!(
        cells,
        [
            "000000020000000000000017000000020000000000000002000000010000000400000001000000040000000200000004000000030000000400000004",
            "00000002000000000000043a00000002000000010000000100000001000000040000223e000000040000223f",
            "000000010000000000000017000000020000000000000004000000050000000400000006",
        ]
    );
}

/// A subscript of an aggregate's array is its element type, so it takes
/// part in arithmetic and comparison; SPG called it `unknown` and refused
/// `(array_agg(i))[1][2] + 1`.
#[test]
fn a_subscript_of_an_aggregated_array_is_its_element() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create table ai (i int[], n numeric[], g bigint[], b bool[], t text[])",
        "insert into ai values ('{1,2}', '{1.5,2}', '{5}', '{t}', '{a}'), \
         ('{3,4}', '{3,4.25}', '{6}', '{f}', '{b}')",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(
            &mut s,
            "select (array_agg(i))[1][2] + 1, (array_agg(n))[2][2] * 2, 1 + (array_agg(n))[1][2], \
             pg_typeof((array_agg(i))[1][2]), (array_agg(i))[2][1] > 1 from ai"
        ),
        ["3|8.50|3|integer|t"]
    );
    assert_eq!(
        ok(
            &mut s,
            "select (array_agg(g))[2][1] + 1, (array_agg(b))[2][1] or false, \
             (array_agg(t))[1][1] || 'z' from ai"
        ),
        ["7|f|az"]
    );
    // and a client is told so: bool (16), text (25), integer (23)
    assert_eq!(
        crate::e2e_array_type_oids_v7400::column_type_oids(
            &mut s,
            "select (array_agg(b))[1][1], (array_agg(t))[1][1], (array_agg(i))[1][1] from ai"
        ),
        [16, 25, 23]
    );
    ok(&mut s, "create extension if not exists hstore");
    assert_eq!(
        crate::e2e_array_type_oids_v7400::column_type_oids(
            &mut s,
            "select (hstore_to_matrix('a=>1'::hstore))[1][1]"
        ),
        [25]
    );
}
