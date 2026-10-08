//! 9.2.0 — `array_agg` over arrays stacks them into one more dimension, as
//! PostgreSQL 18.6 does, and refuses what it refuses: arrays of different
//! lengths, a NULL array beside others, an empty array. SPG made a
//! one-dimensional text[] of each array's text, so `(array_agg(a))[2][1]`
//! raised and every refusal came back as an answer. Expected values are
//! PostgreSQL 18.6's.

use crate::common;
use crate::e2e_array_type_oids_v7400::row_description;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_from_item_describe_wire_v7410::{describe_and_run, server};

#[test]
fn array_agg_stacks_arrays() {
    let (raw, mut s) = server();
    let _guard = common::ChildGuard(raw);
    let v = |rows: &str| format!("(VALUES {rows}) v(a)");
    for (sql, want) in [
        (
            format!(
                "SELECT array_agg(a)::text FROM {}",
                v("(ARRAY[1,2]), (ARRAY[3,4])")
            ),
            "{{1,2},{3,4}}",
        ),
        (
            format!(
                "SELECT pg_typeof(array_agg(a))::text FROM {}",
                v("(ARRAY[1,2]), (ARRAY[3,4])")
            ),
            "integer[]",
        ),
        (
            format!(
                "SELECT array_agg(a)::text FROM {}",
                v("(ARRAY['x','y']), (ARRAY['z',NULL])")
            ),
            "{{x,y},{z,NULL}}",
        ),
        (
            format!(
                "SELECT ((array_agg(a ORDER BY a DESC))[2][1])::text FROM {}",
                v("(ARRAY[1,2]), (ARRAY[3,4])")
            ),
            "1",
        ),
        (
            format!(
                "SELECT array_ndims(array_agg(a))::text FROM {}",
                v("(ARRAY[1,2]), (ARRAY[3,4])")
            ),
            "2",
        ),
        (
            format!(
                "SELECT array_agg(a)::text FROM {}",
                v("(ARRAY[true,false]), (ARRAY[NULL,true])")
            ),
            "{{t,f},{NULL,t}}",
        ),
    ] {
        assert_eq!(describe_and_run(&mut s, &sql, &[]).rows, [want], "{sql}");
    }
    // described as int4[], as PostgreSQL describes it
    describe_and_run(&mut s, "CREATE TABLE ta (a int[])", &[]);
    describe_and_run(&mut s, "INSERT INTO ta VALUES ('{1,2}'), ('{3,4}')", &[]);
    let got = describe_and_run(&mut s, "SELECT array_agg(a ORDER BY a) FROM ta", &[]);
    assert_eq!(got.oids, [1007]);
    assert_eq!(got.rows, ["{{1,2},{3,4}}"]);
    describe_and_run(&mut s, "CREATE TABLE tg (k int, a int[])", &[]);
    describe_and_run(
        &mut s,
        "INSERT INTO tg VALUES (1,'{1,2}'), (1,'{3,4}'), (2,'{5}')",
        &[],
    );
    let cols = row_description(&mut s, "SELECT k, array_agg(a) FROM tg GROUP BY k");
    assert_eq!(cols.iter().map(|c| c.1).collect::<Vec<_>>(), [23, 1007]);
    let sql = "SELECT array_agg(a ORDER BY a)::text FROM tg GROUP BY k ORDER BY k";
    assert_eq!(
        describe_and_run(&mut s, sql, &[]).rows,
        ["{{1,2},{3,4}}", "{{5}}"]
    );
    let got = describe_and_run(
        &mut s,
        "SELECT array_agg(a) FILTER (WHERE k = 1)::text, count(*) FROM tg",
        &[],
    );
    assert_eq!(got.rows, ["{{1,2},{3,4}}"]);
    describe_and_run(&mut s, "INSERT INTO tg VALUES (2,'{6,7}')", &[]);
    for sql in [
        "SELECT k, array_agg(a) FROM tg GROUP BY k".to_string(),
        "SELECT array_agg(a) FILTER (WHERE true) FROM tg".to_string(),
    ] {
        let msgs = query(&mut s, &sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(&sql);
        assert_eq!(
            field(&e.body, b'M').unwrap_or_default(),
            "cannot accumulate arrays of different dimensionality",
            "{sql}"
        );
    }
    for (rows, refusal) in [
        (
            "(ARRAY[1,2]), (ARRAY[3])",
            "cannot accumulate arrays of different dimensionality",
        ),
        (
            "(ARRAY[1,2]), (NULL::int[])",
            "cannot accumulate null arrays",
        ),
        ("(NULL::int[]), (ARRAY[1])", "cannot accumulate null arrays"),
        (
            "('{}'::int[]), ('{}'::int[])",
            "cannot accumulate empty arrays",
        ),
    ] {
        let sql = format!("SELECT array_agg(a) FROM {}", v(rows));
        let msgs = query(&mut s, &sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(&sql);
        assert_eq!(field(&e.body, b'M').unwrap_or_default(), refusal, "{sql}");
    }
}
