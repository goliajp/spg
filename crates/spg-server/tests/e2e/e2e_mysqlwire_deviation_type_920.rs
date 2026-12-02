//! 9.2.0 — MySQL computes a deviation or a variance in DOUBLE whatever it
//! reads: `std(i)` over an INT column, `variance(n)` over a DECIMAL, and the
//! same functions over a window are DOUBLE columns, 23 long, as MySQL 9.7
//! sends them. SPG sent a NEWDECIMAL 2 long over a group and a VAR_STRING
//! over a window.

use crate::e2e_mysqlwire_column_meta_920::defs;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok, spawn};

#[test]
fn a_deviation_is_a_double() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "dv");
    exec_ok(&mut s, "create table t (d double, i int, n decimal(6,2))");
    exec_ok(
        &mut s,
        "insert into t values (1.5, 1, 1.25), (2.5, 3, 2.50)",
    );
    let shown: Vec<(u8, u32)> = defs(
        &mut s,
        "select std(d), stddev_samp(i), variance(n), var_samp(i), stddev_pop(n), var_pop(d) from t",
    )
    .into_iter()
    .map(|(_, _, len, ty, _, _)| (ty, len))
    .collect();
    assert_eq!(shown, [(5, 23); 6]);
    let shown: Vec<(u8, u32)> = defs(&mut s, "select std(i) over (), variance(n) over () from t")
        .into_iter()
        .map(|(_, _, len, ty, _, _)| (ty, len))
        .collect();
    assert_eq!(shown, [(5, 23); 2]);
}
