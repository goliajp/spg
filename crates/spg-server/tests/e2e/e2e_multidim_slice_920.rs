//! 9.2.0 — slices of arrays of more than one dimension.
//!
//! `('{{1,2},{3,4}}'::int[])[1:2][1:1]` was refused with `slice target must
//! be an array`, and `n[1][1:2]` answered NULL. With a slice anywhere in
//! the subscripts every subscript is a slice, a plain `[k]` is `[1:k]`, a
//! dimension with no subscript is taken whole, bounds are clamped to the
//! array's, a NULL bound gives NULL, and more subscripts than dimensions or
//! an empty range give `{}`. Expected values are PostgreSQL 18.6's for the
//! same statements.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn every_subscript_slices_when_one_does() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(
        &mut s,
        "CREATE TABLE ae_ma (d date[], n numeric[], i int[], t text[], b bool[], f float8[])",
    );
    ok(
        &mut s,
        "INSERT INTO ae_ma VALUES ('{{2024-01-01},{2024-01-02}}', '{{1,2},{3,4}}', \
         '{{1,2},{3,4}}', '{{a,b},{c,d}}', '{{t,f},{f,t}}', '{{1,2},{3,4}}')",
    );
    for (sql, want) in [
        ("SELECT ('{{1,2},{3,4}}'::int[])[1:2][1:1]", "{{1},{3}}"),
        (
            "SELECT ('{{1.5,2},{3,4}}'::numeric[])[1:2][1:1]",
            "{{1.5},{3}}",
        ),
        ("SELECT ('{{a,b},{c,d}}'::text[])[2:2][1:2]", "{{c,d}}"),
        (
            "SELECT n[1:2][1:1], i[1:2][1:1], d[2:2][1:1] FROM ae_ma",
            "{{1},{3}}|{{1},{3}}|{{2024-01-02}}",
        ),
        (
            "SELECT t[1:2][2:2], b[1:2][2:2] FROM ae_ma",
            "{{b},{d}}|{{f},{t}}",
        ),
        (
            "SELECT t[1:1], n[2:2], d[2:2], f[1:1] FROM ae_ma",
            "{{a,b}}|{{3,4}}|{{2024-01-02}}|{{1,2}}",
        ),
        (
            "SELECT i[1:2][2], n[1][1:2], i[2][1:2] FROM ae_ma",
            "{{1,2},{3,4}}|{{1,2}}|{{1,2},{3,4}}",
        ),
        (
            "SELECT n[1:1][1:1][1:1], i[3:4], n[3:4] FROM ae_ma",
            "{}|{}|{}",
        ),
        (
            "SELECT (array[[1.5,2.5],[3.5,4.5]])[1:1], (array[['a','b'],['c','d']])[2:2][1:1]",
            "{{1.5,2.5}}|{{c}}",
        ),
        (
            "SELECT ('{{{1,2}},{{3,4}}}'::int[])[1:2][1:1][2:2]",
            "{{{2}},{{4}}}",
        ),
        (
            "SELECT ('{{1,2},{3,4}}'::int[])[NULL:2][1:1] IS NULL, \
             ('{{1,2},{3,4}}'::int[])[1:2][NULL] IS NULL",
            "t|t",
        ),
        (
            "SELECT ('{{1,2},{3,4}}'::int[])[:1][2:], ('{{1,2},{3,4}}'::int[])[:][1:1]",
            "{{2}}|{{1},{3}}",
        ),
        (
            "SELECT ('{{1,2},{3,4}}'::int[])[2:1][1:2], ('{{1,2},{3,4}}'::int[])[0:5][-1:1]",
            "{}|{{1},{3}}",
        ),
        (
            "SELECT ('[0:1][0:1]={{1,2},{3,4}}'::int[])[0:0][1:1], \
             ('[0:1][0:1]={{1,2},{3,4}}'::int[])[1][0:1]",
            "{{2}}|{{3,4}}",
        ),
        (
            "SELECT array_dims(('{{1,2},{3,4}}'::int[])[1:2][2:2]), \
             pg_typeof(('{{1,2},{3,4}}'::int[])[1:2][2:2])",
            "[1:2][1:1]|integer[]",
        ),
        (
            "SELECT x[2][1], y FROM (SELECT ('{{1,2},{3,4}}'::int[])[1:2][2:2] AS x, \
             ('{{1,2},{3,4}}'::bigint[])[2:2][1:2] AS y) q",
            "4|{{3,4}}",
        ),
        (
            "SELECT ('{{1,NULL},{3,4}}'::int[])[1:2][2:2]",
            "{{NULL},{4}}",
        ),
        (
            "SELECT ('{1,2,3}'::int[])[1:2][1:1], ('{1,2,3}'::int[])[2][1:2]",
            "{}|{}",
        ),
        (
            "SELECT ('{{1.5,2},{3,4}}'::float8[])[1:2][1:1], \
             ('{{2024-01-01,2024-01-02}}'::date[])[1][2:2]",
            "{{1.5},{3}}|{{2024-01-02}}",
        ),
        (
            "SELECT ('{{{1,2}},{{3,4}}}'::int[])[1:2][1][2:2], ('{{{1,2}},{{3,4}}}'::text[])[2:2]",
            "{{{2}},{{4}}}|{{{3,4}}}",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
