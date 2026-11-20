//! 9.2.0 — `pg_lsn + numeric`, `numeric + pg_lsn` and `pg_lsn - numeric`
//! take any numeric, as PostgreSQL 18.6 does: the sum is rounded half away
//! from zero to a byte position, a NaN or an infinity is refused (0A000),
//! a position off either end is 22023, and the functions behind the three
//! operators are in `pg_proc`. Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_pg_lsn_shifts_by_any_numeric_as_postgresql() {
    let mut e = Engine::new();
    for (sql, want) in [
        ("SELECT '0/16B3748'::pg_lsn + 1.5", "0/16B374A"),
        (
            "SELECT '0/16B3748'::pg_lsn - 1.5, '0/16B3748'::pg_lsn + 0.5, \
             '0/16B3748'::pg_lsn - 0.5, '0/16B3748'::pg_lsn + (-0.5)",
            "0/16B3747|0/16B3749|0/16B3748|0/16B3748",
        ),
        (
            "SELECT 2.5 + '0/30'::pg_lsn, '0/30'::pg_lsn - 2.5",
            "0/33|0/2E",
        ),
        (
            "SELECT 'FFFFFFFF/FFFFFFFF'::pg_lsn + 0.4",
            "FFFFFFFF/FFFFFFFF",
        ),
        (
            "SELECT 'FFFFFFFF/FFFFFFFF'::pg_lsn + 0.5",
            "ERROR:  22023: pg_lsn out of range",
        ),
        (
            "SELECT '0/1'::pg_lsn - 2.0",
            "ERROR:  22023: pg_lsn out of range",
        ),
        ("SELECT '0/0'::pg_lsn - 0.4", "0/0"),
        (
            "SELECT '0/0'::pg_lsn - 0.5",
            "ERROR:  22023: pg_lsn out of range",
        ),
        (
            "SELECT '0/10'::pg_lsn + 'NaN'::numeric",
            "ERROR:  0A000: cannot add NaN to pg_lsn",
        ),
        (
            "SELECT '0/10'::pg_lsn - 'NaN'::numeric",
            "ERROR:  0A000: cannot subtract NaN from pg_lsn",
        ),
        (
            "SELECT '0/10'::pg_lsn + '-Infinity'::numeric",
            "ERROR:  0A000: cannot convert infinity to pg_lsn",
        ),
        (
            "SELECT o.oid, oprcode, oprcode::oid, obj_description(o.oid, 'pg_operator') \
             FROM pg_operator o WHERE o.oid IN (5025, 5026, 5027) ORDER BY 1",
            "5025|pg_lsn_pli|5022|add\n5026|numeric_pl_pg_lsn|5023|add\n\
             5027|pg_lsn_mii|5024|subtract",
        ),
        (
            "SELECT pg_lsn_pli('0/1', 2), numeric_pl_pg_lsn(2, '0/1'), pg_lsn_mii('0/9', 2)",
            "0/3|0/3|0/7",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
