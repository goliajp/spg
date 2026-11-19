//! 9.2.0 — the float8 aggregates keep PostgreSQL 18.6's accumulators: a
//! sum, and the variance and regression families' running sums of squared
//! deviations (Youngs-Cramer). Finite inputs that drive one to infinity
//! are refused, `value out of range: overflow`, where SPG answered
//! Infinity; an infinite input makes a deviation NaN, where SPG answered
//! 0; and the deviations round as PostgreSQL's do. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_float_aggregate_overflows_and_rounds_as_postgresql() {
    let mut e = Engine::new();
    let overflow = "ERROR:  22003: value out of range: overflow";
    for (sql, want) in [
        (
            "SELECT avg(x) FROM (VALUES (1e300::float8), (1e300::float8)) v(x)",
            "1e+300",
        ),
        (
            "SELECT sum(x) FROM (VALUES (1e308::float8), (1e308::float8)) v(x)",
            overflow,
        ),
        (
            "SELECT avg(x) FROM (VALUES (1e308::float8), (1e308::float8)) v(x)",
            overflow,
        ),
        (
            "SELECT stddev(x) FROM (VALUES (1e300::float8), (2e300::float8)) v(x)",
            overflow,
        ),
        (
            "SELECT variance(x) FROM (VALUES (1e200::float8), (-1e200::float8)) v(x)",
            overflow,
        ),
        (
            "SELECT var_pop(x), stddev_pop(x) FROM (VALUES (1e160::float8), (1e160::float8)) v(x)",
            "0|0",
        ),
        (
            "SELECT regr_sxx(x, x) FROM (VALUES (1e200::float8), (-1e200::float8)) v(x)",
            overflow,
        ),
        (
            "SELECT stddev(x) FROM (VALUES ('Infinity'::float8), (1)) v(x)",
            "NaN",
        ),
        (
            "SELECT var_pop(x) FROM (VALUES ('Infinity'::float8)) v(x)",
            "NaN",
        ),
        (
            "SELECT covar_pop(x, y), regr_syy(y, x) FROM (VALUES ('Infinity'::float8, 1::float8)) v(x, y)",
            "NaN|0",
        ),
        (
            "SELECT regr_sxx(1::float8, 'Infinity'::float8), regr_syy(1::float8, 'Infinity'::float8)",
            "NaN|0",
        ),
        (
            "SELECT sum(x) FROM (VALUES ('Infinity'::float8), (1e308)) v(x)",
            "Infinity",
        ),
        (
            "SELECT sum(x) FROM (VALUES (3e38::real), (3e38::real)) v(x)",
            overflow,
        ),
        (
            "SELECT sum(x) FROM (VALUES (3e38::real), (3e38::float8)) v(x)",
            "6.000000005497756e+38",
        ),
        (
            "SELECT stddev(x), variance(x), var_pop(x) FROM \
             (VALUES (1.5::float8), (2.25), (3.125), (1e10)) v(x)",
            "4999999998.854167|2.499999998854167e+19|1.874999999140625e+19",
        ),
        (
            "SELECT corr(x, y), regr_slope(y, x), regr_sxx(y, x) FROM \
             (VALUES (1.5::float8, 2.0::float8), (2.25, 3.5), (3.125, 4.75)) v(x, y)",
            "0.9953165397385204|1.6850393700787403|1.3229166666666665",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
