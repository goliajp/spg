//! 9.2.0 — a join's `USING` list is refused where PostgreSQL 18.6's
//! analysis refuses it: a name written twice (42701), one the left side
//! has more than once (42702) or not at all, one the right side has not
//! (42703). A column an earlier `USING` merged counts once, and after a
//! comma a join's left side is the item before it alone. SPG joined on the
//! first of two `id` columns, and named the missing one as `a1.nosuch`.
//! Expected values are PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_using_list_is_checked_against_both_sides() {
    let mut e = Engine::new();
    for (sql, want) in [
        ("CREATE TABLE a1 (id int, x int)", ""),
        ("CREATE TABLE b1 (id int, y int)", ""),
        ("CREATE TABLE c1 (id int, z int)", ""),
        (
            "SELECT count(*) FROM a1 JOIN b1 ON a1.id = b1.id LEFT JOIN c1 USING (id)",
            r#"ERROR:  42702: common column name "id" appears more than once in left table"#,
        ),
        (
            "SELECT count(*) FROM a1 JOIN b1 USING (nosuch)",
            r#"ERROR:  42703: column "nosuch" specified in USING clause does not exist in left table"#,
        ),
        (
            "SELECT count(*) FROM a1 JOIN b1 USING (x)",
            r#"ERROR:  42703: column "x" specified in USING clause does not exist in right table"#,
        ),
        (
            "SELECT count(*) FROM a1 JOIN b1 USING (id, id)",
            r#"ERROR:  42701: column name "id" appears more than once in USING clause"#,
        ),
        (
            "SELECT count(*) FROM a1 JOIN b1 USING (id) JOIN c1 USING (id)",
            "0",
        ),
        ("SELECT count(*) FROM a1, b1 JOIN c1 USING (id)", "0"),
        (
            "SELECT count(*) FROM a1 JOIN b1 USING (id), c1 JOIN a1 q USING (id)",
            "0",
        ),
        (
            "SELECT count(*) FROM a1 LEFT JOIN b1 USING (id) RIGHT JOIN c1 USING (id)",
            "0",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
