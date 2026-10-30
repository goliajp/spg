//! 9.2.0 — `GROUP BY ()`, the empty grouping set, is one group of every
//! row, as on PostgreSQL 18.6; SPG refused it as a syntax error. The empty
//! set `GROUPING SETS (())` also parses to was printed back as a bare
//! `GROUP BY`, so a view over it could not be read.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn the_empty_grouping_set_is_one_group_of_every_row() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create table t(k int, v int)");
    ok(&mut s, "insert into t values (1,10),(1,20),(2,30)");
    ok(
        &mut s,
        "create view gv as select count(*) as n from t group by ()",
    );
    ok(
        &mut s,
        "create view gs as select count(*) as n from t group by grouping sets (())",
    );
    for (sql, want) in [
        ("select count(*) from t group by ()", vec!["3"]),
        ("select count(*) from t where false group by ()", vec!["0"]),
        ("select 1 from t group by ()", vec!["1"]),
        (
            "select count(*) from t group by (), k order by 1",
            vec!["1", "2"],
        ),
        (
            "select k, count(*) from t group by k, () order by 1",
            vec!["1|2", "2|1"],
        ),
        (
            "select count(*) from t group by () having count(*) > 5",
            vec![],
        ),
        (
            "select n from (select count(*) as n from t where false group by ()) s",
            vec!["0"],
        ),
        ("select * from gv", vec!["3"]),
        ("select * from gs", vec!["3"]),
        (
            "select pg_get_viewdef('gv')",
            vec![" SELECT count(*) AS n\n   FROM t\n  GROUP BY ();"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    let (code, msg, position) = refused(&mut s, "select k from t group by ()");
    assert_eq!(code, "42803");
    assert_eq!(
        msg,
        "column \"t.k\" must appear in the GROUP BY clause or be used in an aggregate function"
    );
    assert_eq!(position, Some("8".to_string()));
}
