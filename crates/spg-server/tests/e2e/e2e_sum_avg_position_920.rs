//! 9.2.0 — the built-in `sum` or `avg` over a type it does not take is
//! refused under the call's name, as PostgreSQL 18.6 refuses it; SPG
//! carried no position for it.

use crate::common;
use crate::e2e_error_position_900::{at, open, refused, run};

#[test]
fn a_sum_of_a_type_it_does_not_take_points_at_the_call() {
    let dir = common::tmp_base().join(format!("spg-e2e-sum-pos-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(&mut s, "CREATE TABLE zd (s text)");
    for (sql, needle, code, want) in [
        (
            "SELECT 1, sum(s) FROM zd",
            "sum(",
            "42883",
            "function sum(text) does not exist",
        ),
        (
            "SELECT 1, sum('1')",
            "sum(",
            "42725",
            "function sum(unknown) is not unique",
        ),
    ] {
        let (got_code, msg, pos) = refused(&mut s, sql);
        assert_eq!((got_code.as_str(), msg.as_str()), (code, want), "{sql}");
        assert_eq!(pos.as_deref(), Some(at(sql, needle).as_str()), "{sql}");
    }
}
