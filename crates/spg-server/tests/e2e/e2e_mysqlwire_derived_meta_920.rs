//! 9.2.0 — a column read from a derived table or a view that computes it
//! takes the MySQL type, length and NOT NULL of the expression it reads, as
//! MySQL 9.7 sends it and as SPG sends the expression written outside:
//! `select x from (select i + 0 x from t) d` is a BIGINT of 12, NOT NULL as
//! `i` is, `coalesce(ti, i)` an INT of 11. That holds through a `*`, a
//! view, and a derived table over another. SPG sent each as the bare type
//! it computes to (a BIGINT of 20, a DECIMAL of length 2, a DOUBLE of 22),
//! nullable.

use crate::e2e_mysqlwire_column_meta_920::defs;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok, spawn};

const ITEMS: &str = "i + 0 x, ti * 2 y, d / 2 z, f + 1 g, coalesce(ti, i) h, i k, abs(d) a";

#[test]
fn a_computed_column_keeps_its_type_outside() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "dm");
    exec_ok(
        &mut s,
        "create table t (i int not null, ti tinyint, d decimal(5,2) not null, f double)",
    );
    exec_ok(&mut s, "insert into t values (1, 2, 1.5, 2.5)");
    exec_ok(&mut s, &format!("create view v as select {ITEMS} from t"));
    // type, length, decimals, and NOT NULL
    let want: Vec<(u8, u32, u8, bool)> = vec![
        (8, 12, 0, true),
        (8, 5, 0, false),
        (246, 11, 6, false),
        (5, 23, 31, false),
        (3, 11, 0, true),
        (3, 11, 0, true),
        (246, 7, 2, true),
    ];
    let outer = "select x, y, z, g, h, k, a";
    for from in [
        format!("from (select {ITEMS} from t) dt"),
        String::from("from v"),
        String::from("from (select * from v) w"),
        String::from("from (select v.* from v) w"),
        format!("from (select x, y, z, g, h, k, a from (select {ITEMS} from t) d1) d2"),
    ] {
        let sql = format!("{outer} {from}");
        let shown: Vec<(u8, u32, u8, bool)> = (defs(&mut s, &sql).into_iter())
            .map(|(_, _, len, ty, flags, dec)| (ty, len, dec, flags & 1 != 0))
            .collect();
        assert_eq!(shown, want, "{sql}");
    }
    // a qualifier picks the derived table among those with the name
    let b = defs(
        &mut s,
        "select b.x from (select 1 x) a, (select i + 0 x from t) b",
    );
    assert_eq!((b[0].3, b[0].2, b[0].4 & 1), (8, 12, 1));
    // through a `*`, the qualifier names the derived table, not what it reads
    let w = defs(&mut s, "select w.x from (select * from v) w");
    assert_eq!((w[0].3, w[0].2, w[0].4 & 1), (8, 12, 1));
    // and among FROM items, the one that has the column
    let b = defs(
        &mut s,
        "select x from (select 1 y) a, (select i + 0 x from t) b",
    );
    assert_eq!((b[0].3, b[0].2, b[0].4 & 1), (8, 12, 1));
}
