//! 9.2.0 — the refusal of json as a sort or grouping key stands under the
//! key, as PostgreSQL 18.6 places it.

use crate::common;
use crate::e2e_error_position_900::{open, refused, run};

#[test]
fn a_json_key_refusal_points_at_the_key() {
    let dir = common::tmp_base().join(format!("spg-e2e-jsonkey-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(&mut s, "CREATE TABLE j (id int, d json)");
    for (sql, needle) in [
        ("SELECT id FROM j ORDER BY d", "d"),
        ("SELECT min(id) OVER (PARTITION BY d) FROM j", "d)"),
        ("SELECT count(DISTINCT d) FROM j", "d)"),
    ] {
        let (code, msg, pos) = refused(&mut s, sql);
        assert_eq!(code, "42883", "{sql}: {msg}");
        let want = sql.rfind(needle).map(|i| (i + 1).to_string());
        assert_eq!(pos, want, "{sql}: {msg}");
    }
}
