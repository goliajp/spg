//! 9.2.0 — a subquery's output column that two implicit collations
//! conflicted in has no collation, as on PostgreSQL 18.6: beside a literal
//! or a collated column it takes theirs, and alone it is refused where one
//! is needed — sorting or grouping by it, upper() and lower() of it, max()
//! comparing two of its values, storing it with CREATE TABLE AS — while
//! `collation for` it is NULL. Expected values are PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_conflicted_column_has_no_collation() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "CREATE TABLE t (a text COLLATE \"C\", b text COLLATE \"POSIX\", c text)",
                "",
            ),
            ("INSERT INTO t VALUES ('x','y','z'), ('p','q','r')", ""),
            (
                "CREATE TABLE e (a text COLLATE \"C\", b text COLLATE \"POSIX\")",
                "",
            ),
            (
                "SELECT x FROM (SELECT a || b AS x FROM t) s ORDER BY 1",
                "ERROR:  42P22: could not determine which collation to use for string comparison",
            ),
            (
                "SELECT x FROM (SELECT a || b AS x FROM e) s ORDER BY 1",
                "ERROR:  42P22: could not determine which collation to use for string comparison",
            ),
            (
                "SELECT x FROM (SELECT a || b AS x FROM t) s GROUP BY x",
                "ERROR:  42P22: could not determine which collation to use for string hashing",
            ),
            (
                "SELECT DISTINCT x FROM (SELECT a || b AS x FROM t) s",
                "ERROR:  42P22: could not determine which collation to use for string hashing",
            ),
            ("SELECT x = 'xy' FROM (SELECT a || b AS x FROM t) s", "t\nf"),
            (
                "SELECT x FROM (SELECT a || b AS x FROM t) s WHERE x < 'z'",
                "xy\npq",
            ),
            (
                "SELECT x || c FROM (SELECT a || b AS x, c FROM t) s ORDER BY 1",
                "pqr\nxyz",
            ),
            (
                "SELECT x FROM (SELECT a || b AS x FROM t) s ORDER BY x COLLATE \"C\"",
                "pq\nxy",
            ),
            (
                "SELECT x FROM (SELECT a AS x FROM t UNION ALL SELECT b FROM t) s ORDER BY 1",
                "ERROR:  42P22: could not determine which collation to use for string comparison",
            ),
            (
                "SELECT x FROM (SELECT a AS x FROM t UNION ALL SELECT b FROM t) s WHERE x = 'x'",
                "x",
            ),
            ("SELECT x < a FROM (SELECT a || b AS x, a FROM t) s", "f\nf"),
            (
                "SELECT upper(x) FROM (SELECT a || b AS x FROM t) s",
                "ERROR:  42P22: could not determine which collation to use for upper() function",
            ),
            (
                "SELECT a FROM t UNION ALL SELECT b FROM t ORDER BY 1",
                "ERROR:  42P22: could not determine which collation to use for string comparison",
            ),
            (
                "SELECT a FROM e UNION ALL SELECT b FROM e ORDER BY 1",
                "ERROR:  42P22: could not determine which collation to use for string comparison",
            ),
            (
                "SELECT x FROM (SELECT a AS x FROM t) s UNION SELECT b FROM t ORDER BY 1",
                "ERROR:  42P21: collation mismatch between implicit collations \"C\" and \"POSIX\"",
            ),
            (
                "SELECT y FROM (SELECT x AS y FROM (SELECT a || b AS x FROM t) s) s2 ORDER BY 1",
                "ERROR:  42P22: could not determine which collation to use for string comparison",
            ),
            (
                "WITH w AS (SELECT a || b AS x FROM t) SELECT x FROM w ORDER BY 1",
                "ERROR:  42P22: could not determine which collation to use for string comparison",
            ),
            (
                "SELECT max(x) FROM (SELECT a || b AS x FROM t) s",
                "ERROR:  42P22: could not determine which collation to use for string comparison",
            ),
            (
                "SELECT x FROM (SELECT a || b AS x FROM t) s ORDER BY x || 'z'",
                "pq\nxy",
            ),
        ],
    );
}

#[test]
fn what_needs_a_collation_refuses_it_alone() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "create table t (a text collate \"C\", b text collate \"POSIX\", c text)",
                "",
            ),
            ("insert into t values ('x','y','z'), ('p','q','r')", ""),
            (
                "create table e (a text collate \"C\", b text collate \"POSIX\")",
                "",
            ),
            ("insert into e values ('x','y')", ""),
            (
                "select upper(x) from (select a || b as x from t) s",
                "ERROR:  42P22: could not determine which collation to use for upper() function",
            ),
            (
                "select lower(x), initcap(x) from (select a || b as x from t) s",
                "ERROR:  42P22: could not determine which collation to use for lower() function",
            ),
            (
                "select upper(x) from (select a || b as x from t where false) s",
                "",
            ),
            (
                "select upper(x || 'a') from (select a || b as x from t) s",
                "XYA\nPQA",
            ),
            (
                "select upper(x || c) from (select a || b as x, c from t) s",
                "XYZ\nPQR",
            ),
            (
                "select max(x) from (select a || b as x from t) s",
                "ERROR:  42P22: could not determine which collation to use for string comparison",
            ),
            ("select max(x) from (select a || b as x from e) s", "xy"),
            (
                "select min(x) from (select a || b as x from t) s",
                "ERROR:  42P22: could not determine which collation to use for string comparison",
            ),
            (
                "select collation for (x) from (select a || b as x from e) s",
                "NULL",
            ),
            (
                "select length(x), x like 'x%' from (select a || b as x from e) s",
                "2|t",
            ),
            (
                "select x ilike 'X%' from (select a || b as x from e) s",
                "t",
            ),
            (
                "create table ct as select a || b as x from t",
                "ERROR:  42P22: no collation was derived for column \"x\" with collatable type text",
            ),
            (
                "select upper(x) from (select x from (select a || b as x from t) s) s2",
                "ERROR:  42P22: could not determine which collation to use for upper() function",
            ),
            (
                "select string_agg(x, ',') from (select a || b as x from t) s",
                "xy,pq",
            ),
            ("select x > 'a' from (select a || b as x from e) s", "t"),
        ],
    );
}
