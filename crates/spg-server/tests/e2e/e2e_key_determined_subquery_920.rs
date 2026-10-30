//! 9.2.0 — grouped by a primary key, a subquery reads the other columns of
//! that key's table, as on PostgreSQL 18.6: `select id, (select t.v from t
//! where t.k = p.x) from p group by id`. The grouped row carried only the
//! keys and the aggregates, so SPG answered `missing FROM-clause entry for
//! table "p"`, or `column "x" does not exist` unqualified.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_subquery_reads_what_the_grouped_primary_key_determines() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create table p(id int primary key, x int, y text)");
    ok(&mut s, "create table t(k int, v int)");
    ok(&mut s, "create table q(id int primary key, z int)");
    ok(&mut s, "insert into p values (1,1,'a'),(2,2,'b')");
    ok(&mut s, "insert into t values (1,10),(2,20)");
    ok(&mut s, "insert into q values (1,100),(2,200)");
    for (sql, want) in [
        (
            "select id, (select t.v from t where t.k = p.x) from p group by id order by 1",
            vec!["1|10", "2|20"],
        ),
        (
            "select id, (select t.v from t where t.k = x) from p group by id order by 1",
            vec!["1|10", "2|20"],
        ),
        (
            "select id, x, (select y) from p group by id order by 1",
            vec!["1|1|a", "2|2|b"],
        ),
        (
            "select id, exists (select 1 from t where t.k = p.x and t.v > 10) from p \
             group by id order by 1",
            vec!["1|f", "2|t"],
        ),
        (
            "select id from p group by id having (select t.v from t where t.k = p.x) > 10",
            vec!["2"],
        ),
        (
            "select id from p group by id order by (select t.v from t where t.k = p.x) desc",
            vec!["2", "1"],
        ),
        (
            "select p.id, q.id, (select p.x + q.z) from p join q on q.id = p.x \
             group by p.id, q.id order by 1",
            vec!["1|1|101", "2|2|202"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    // a key grouped on one side of a join determines nothing on the other
    let (code, msg, position) = refused(
        &mut s,
        "select p.id, (select q.z) from p join q on q.id = p.x group by p.id",
    );
    assert_eq!(code, "42803");
    assert_eq!(
        msg,
        "subquery uses ungrouped column \"q.z\" from outer query"
    );
    assert_eq!(position, Some("22".to_string()));
}
