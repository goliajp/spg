//! 9.2.0 — the functions PostgreSQL 18.6's own aggregates are built of are
//! callable and nameable in `CREATE AGGREGATE`: `count`'s `int8inc_any`, the
//! integer sums, `float8_accum` over `{N, Sx, Sxx}` and its finals, the
//! integer averages' `{count, sum}` state, and the per-type larger and
//! smaller functions, an untyped argument read as their type. SPG knew
//! none of them as a transition function, and a few not at all.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_aggregate_is_built_of_postgresql_s_own_parts() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in [
        (
            "SELECT int8inc_any(5::bigint, 'x'), int4_sum(NULL::bigint, 3), \
             int2_sum(10::bigint, 2::smallint)",
            "6|3|12",
        ),
        (
            "SELECT float8_accum('{0,0,0}'::float8[], 2.5), float8_avg('{2,5,13}'::float8[]), \
             float8_var_samp('{3,6,14}'::float8[])",
            "{1,2.5,0}|2.5|7",
        ),
        (
            "SELECT int4_avg_accum('{2,10}'::int8[], 5), int8_avg('{3,10}'::int8[])",
            "{3,15}|3.3333333333333333",
        ),
        (
            "SELECT time_larger('10:00', '11:00'), timestamp_larger('2020-01-01', '2021-01-01'), \
             interval_smaller('1 day', '2 hours')",
            "11:00:00|2021-01-01 00:00:00|02:00:00",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    assert_eq!(
        refused(
            &mut s,
            "SELECT int4_avg_combine('{1,2}'::int8[], '{3,4}'::int8[])"
        )
        .1,
        "aggregate function called in non-aggregate context"
    );
    for sql in [
        "CREATE AGGREGATE mycount(anyelement) (SFUNC = int8inc_any, STYPE = int8, \
         INITCOND = '0')",
        "CREATE AGGREGATE mysum(int) (SFUNC = int4_sum, STYPE = int8)",
        "CREATE AGGREGATE myavg(float8) (SFUNC = float8_accum, STYPE = float8[], \
         FINALFUNC = float8_avg, INITCOND = '{0,0,0}')",
        "CREATE AGGREGATE myavg4(int) (SFUNC = int4_avg_accum, STYPE = int8[], \
         FINALFUNC = int8_avg, INITCOND = '{0,0}')",
        "CREATE AGGREGATE mymax(int) (SFUNC = int4larger, STYPE = int)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT mycount(x), mysum(x), myavg(x::float8), myavg4(x), mymax(x) \
             FROM (VALUES (1), (NULL), (2), (6)) v(x)"
        ),
        "3|9|3|3.0000000000000000|6"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn their_results_are_described_with_their_types() {
    let (raw, mut s) = crate::e2e_from_item_describe_wire_v7410::server();
    let _guard = crate::common::ChildGuard(raw);
    let d = crate::e2e_from_item_describe_wire_v7410::describe_and_run(
        &mut s,
        "SELECT int8inc_any(5::bigint, 'x'), float8_accum('{0,0,0}'::float8[], 2.5), \
         int8_avg('{3,10}'::int8[])",
        &[],
    );
    assert_eq!(d.oids, vec![20, 1022, 1700]);
    assert_eq!(d.rows, vec!["6"]);
}
