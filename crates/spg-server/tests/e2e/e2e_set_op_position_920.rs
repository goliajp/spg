//! 9.2.0 — a set operation whose branches differ in their number of
//! columns was refused with no place. PostgreSQL 18.6 points at the first
//! item of the first branch whose count differs from the first branch's.

use crate::e2e_error_position_900::{open, refused};

#[test]
fn a_column_count_mismatch_points_at_the_branch() {
    let dir = crate::common::tmp_base().join(format!("spg-e2e-setop-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = crate::common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = crate::common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    // the statement, its operation, and the 1-based place PostgreSQL gives
    for (sql, op, at) in [
        ("select 1, 2 union select 3", "UNION", 26),
        ("select 1 union all select 2, 3", "UNION", 27),
        ("select 1 intersect select 2, 3", "INTERSECT", 27),
        ("select 1 except select 2, 3", "EXCEPT", 24),
        ("select 1 union select 2 union select 3, 4", "UNION", 38),
        ("(select 1) union (select 2, 3)", "UNION", 26),
        ("select 1 union select 2, 3 union select 4", "UNION", 23),
        ("select 1, 2 union select 3 order by 1", "UNION", 26),
    ] {
        let (code, msg, pos) = refused(&mut s, sql);
        assert_eq!(code, "42601", "{sql}");
        assert_eq!(
            msg,
            format!("each {op} query must have the same number of columns"),
            "{sql}"
        );
        assert_eq!(pos.as_deref(), Some(at.to_string().as_str()), "{sql}");
    }
    std::fs::remove_dir_all(&dir).ok();
}
