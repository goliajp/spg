//! 9.2.0 — two collations are told apart as PostgreSQL 18.6 tells them:
//! collations made with CREATE COLLATION are different collations even
//! where they are performed alike, and different from the built-in one
//! they were made from, so comparing, concatenating or setting together
//! columns of two of them is refused. Expected values are PostgreSQL
//! 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn two_made_collations_are_two_collations() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create collation c1 from \"C\"", ""),
            ("create collation c2 from \"C\"", ""),
            (
                "create table t52 (a text collate c1, b text collate c2, c text collate \"C\")",
                "",
            ),
            ("insert into t52 values ('x', 'y', 'z')", ""),
            (
                "select a < b from t52",
                "ERROR:  42P22: could not determine which collation to use for string comparison",
            ),
            (
                "select a || b from t52 order by 1",
                "ERROR:  42P21: collation mismatch between implicit collations \"c1\" and \"c2\"",
            ),
            (
                "select a < c from t52",
                "ERROR:  42P22: could not determine which collation to use for string comparison",
            ),
            ("select a < a from t52", "f"),
            (
                "select x from (select a as x from t52 union all select b from t52) s order by 1",
                "ERROR:  42P22: could not determine which collation to use for string comparison",
            ),
            (
                "select a from t52 union select b from t52",
                "ERROR:  42P21: collation mismatch between implicit collations \"c1\" and \"c2\"",
            ),
            (
                "insert into t52 values ('B', 'b', 'C'), ('a', 'A', 'c')",
                "",
            ),
            (
                "select max(a), min(a), greatest(a, a) from t52 group by c order by c collate \"C\"",
                "ERROR:  42803: column \"t52.a\" must appear in the GROUP BY clause or be used in an aggregate function",
            ),
            ("select a from t52 order by a", "B\na\nx"),
            ("select a from t52 where a < 'b' order by a", "B\na"),
            ("create collation ce from \"en_US\"", ""),
            ("create table te (e text collate ce, g int)", ""),
            ("insert into te values ('a', 1), ('B', 1)", ""),
            ("select e from te order by e", "a\nB"),
            (
                "select max(e), min(e), greatest('a'::text collate ce, 'B') from te group by g",
                "B|a|B",
            ),
            ("select e < 'b' from te order by e", "t\nf"),
            ("select greatest(e, 'b') from te order by e", "b\nB"),
        ],
    );
}
