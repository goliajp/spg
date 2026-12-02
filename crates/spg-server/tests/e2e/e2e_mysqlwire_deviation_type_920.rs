//! 9.2.0 — MySQL computes a deviation or a variance in DOUBLE whatever it
//! reads: `std(i)` over an INT column, `variance(n)` over a DECIMAL, and the
//! same functions over a window are DOUBLE columns, 23 long, as MySQL 9.7
//! sends them. SPG sent a NEWDECIMAL 2 long over a group and a VAR_STRING
//! over a window.

use crate::e2e_mysqlwire_column_meta_920::defs;
use crate::e2e_mysqlwire_query::{
    auth_open_mode_with_db, err_of, exec_ok, query_rows, query_scalar, spawn,
};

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

// The last digit is MySQL's own: it keeps a running mean, where SPG kept
// PostgreSQL's running sum. A deviation past DOUBLE's range is 1690.
#[test]
fn a_variance_rounds_as_mysql_does() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "dv");
    exec_ok(&mut s, "create table t (d double, i int)");
    exec_ok(&mut s, "insert into t values (1.5, 1), (2, 2), (3, 4)");
    let row = query_rows(
        &mut s,
        "select variance(d), std(d), var_samp(d), variance(i), var_samp(i) from t",
    );
    let row: Vec<&str> = row[0].iter().map(|v| v.as_deref().unwrap()).collect();
    assert_eq!(
        row,
        [
            "0.388888888888889",
            "0.6236095644623236",
            "0.5833333333333335",
            "1.5555555555555554",
            "2.333333333333333"
        ]
    );
    let over = "select variance(i) over () from t limit 1";
    assert_eq!(query_scalar(&mut s, over), "1.5555555555555554");
    exec_ok(&mut s, "create table h (x double)");
    exec_ok(&mut s, "insert into h values (1e308), (-1e308)");
    let refused = err_of(&mut s, "select variance(x) from h");
    assert_eq!((refused.0, refused.1.as_str()), (1690, "22003"));
}
