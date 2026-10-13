//! 9.2.0 — `public.t`, written so while the search path finds another `t`
//! first, is public's table everywhere, as on PostgreSQL 18.6: an
//! inheritance or partition parent's expansion read the other schema's
//! table in its place (rows silently wrong, every release), and REFRESH /
//! DROP MATERIALIZED VIEW refused the view.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_written_public_parent_is_publics() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s2",
        "CREATE TABLE t (a int)",
        "CREATE TABLE tc (b int) INHERITS (t)",
        "INSERT INTO t VALUES (1)",
        "INSERT INTO tc VALUES (2, 20)",
        "CREATE TABLE s2.t (a int)",
        "INSERT INTO s2.t VALUES (99)",
        "CREATE TABLE pt (k int, v text) PARTITION BY RANGE (k)",
        "CREATE TABLE pt1 PARTITION OF pt FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE pt2 PARTITION OF pt FOR VALUES FROM (10) TO (20)",
        "INSERT INTO pt VALUES (1, 'a'), (15, 'b')",
        "CREATE TABLE s2.pt (k int, v text)",
        "INSERT INTO s2.pt VALUES (5, 'shadow')",
        "CREATE MATERIALIZED VIEW public.mv AS SELECT 1 AS x",
        "CREATE TABLE s2.mv (x int)",
        "SET search_path = s2, public",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT a FROM public.t ORDER BY a", "1\n2\n"),
        ("SELECT a FROM t ORDER BY a", "99\n"),
        ("SELECT k, v FROM public.pt ORDER BY k", "1|a\n15|b\n"),
        ("SELECT k, v FROM public.pt WHERE k = 15", "15|b\n"),
        ("SELECT k, v FROM pt ORDER BY k", "5|shadow\n"),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "UPDATE public.t SET a = a + 100");
    assert_eq!(
        rows(&mut s, "SELECT a FROM public.t ORDER BY a"),
        "101\n102\n"
    );
    ok(&mut s, "DELETE FROM public.t WHERE a > 100");
    assert_eq!(rows(&mut s, "SELECT count(*) FROM public.t"), "0\n");
    assert_eq!(rows(&mut s, "SELECT a FROM t"), "99\n");
    ok(&mut s, "REFRESH MATERIALIZED VIEW public.mv");
    assert_eq!(rows(&mut s, "SELECT * FROM public.mv"), "1\n");
    ok(&mut s, "DROP MATERIALIZED VIEW public.mv");
    child.kill().unwrap();
    child.wait().unwrap();
}
