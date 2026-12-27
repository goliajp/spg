//! 9.2.0 — an EXCEPTION of a PL/pgSQL block that undoes a change of a table.
//!
//! In a transaction that works on a copy of the database, such a statement
//! takes what others have committed to the table into the copy, and notes
//! that it is there. The EXCEPTION put back the copy and left the note, so
//! after an own write to the table the COMMIT lost the others' rows.

use crate::e2e_copy_freeze_920::copy;
use crate::e2e_drop_column_920::{across_restarts, reconnect, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

const LEVELS: [&str; 2] = ["BEGIN", "BEGIN ISOLATION LEVEL REPEATABLE READ"];

fn rows_of_others_stay_beside(change: &str) {
    for level in LEVELS {
        let dir = unique_dir();
        let (child, mut a) = start(&dir);
        for sql in ["CREATE TABLE t (i int)", level, "CREATE TABLE z (i int)"] {
            ok(&mut a, sql);
        }
        ok(&mut reconnect(&dir), "INSERT INTO t VALUES (1)");
        let undone = format!(
            "DO $$ BEGIN BEGIN {change}; RAISE EXCEPTION 'x'; \
             EXCEPTION WHEN OTHERS THEN NULL; END; END $$"
        );
        ok(&mut a, &undone);
        ok(&mut a, "INSERT INTO t VALUES (2)");
        ok(&mut a, "COMMIT");
        let mut child = across_restarts(&dir, child, |s| {
            let rows = ok(s, "SELECT i FROM t ORDER BY i");
            assert_eq!(rows, ["1", "2"], "{level}, {change}");
        });
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

#[test]
fn a_statistics_target_undone() {
    rows_of_others_stay_beside("ALTER TABLE t ALTER COLUMN i SET STATISTICS 50");
}

#[test]
fn a_column_undone() {
    rows_of_others_stay_beside("ALTER TABLE t ADD COLUMN w int");
}

#[test]
fn a_role_undone() {
    let undone = "DO $$ BEGIN BEGIN CREATE ROLE gone; GRANT member TO other; RAISE EXCEPTION 'x'; \
                  EXCEPTION WHEN OTHERS THEN NULL; END; CREATE ROLE kept#; END $$";
    let dir = unique_dir();
    let (child, mut a) = start(&dir);
    ok(&mut a, "CREATE ROLE member");
    ok(&mut a, "CREATE ROLE other");
    ok(&mut a, &undone.replace('#', "0"));
    for (n, level) in LEVELS.iter().enumerate() {
        ok(&mut a, level);
        ok(&mut a, &undone.replace('#', &(n + 1).to_string()));
        ok(&mut a, "COMMIT");
    }
    let mut child = across_restarts(&dir, child, |s| {
        let roles = "SELECT rolname FROM pg_roles WHERE rolname IN ('gone') \
                     OR rolname LIKE 'kept%' ORDER BY 1";
        assert_eq!(ok(s, roles), ["kept0", "kept1", "kept2"]);
        let members = "SELECT count(*) FROM pg_auth_members m JOIN pg_roles r \
                       ON r.oid = m.roleid WHERE r.rolname = 'member'";
        assert_eq!(ok(s, members), ["0"]);
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

/// `body` in a block of its own that an EXCEPTION undoes.
pub(crate) fn undone(body: &str) -> String {
    format!(
        "DO $$ BEGIN BEGIN {body}; RAISE EXCEPTION 'x'; EXCEPTION WHEN OTHERS THEN NULL; END; END $$"
    )
}

#[test]
fn a_sequence_restart_undone() {
    let (mut child, mut a) = start(&unique_dir());
    ok(&mut a, "CREATE SEQUENCE sq");
    for _ in 0..3 {
        ok(&mut a, "SELECT nextval('sq')");
    }
    ok(&mut a, "BEGIN");
    let restart = "ALTER SEQUENCE sq RESTART WITH 1; PERFORM nextval('sq')";
    ok(&mut a, &undone(restart));
    assert_eq!(ok(&mut a, "SELECT nextval('sq')"), ["4"]);
    ok(&mut a, "COMMIT");
    assert_eq!(ok(&mut a, "SELECT nextval('sq')"), ["5"]);
    // the statement itself drew 6 before the part undone
    let drew = "DO $$ BEGIN PERFORM nextval('sq'); BEGIN ALTER SEQUENCE sq RESTART WITH 1; \
                RAISE EXCEPTION 'x'; EXCEPTION WHEN OTHERS THEN NULL; END; END $$";
    ok(&mut a, "BEGIN");
    ok(&mut a, drew);
    assert_eq!(ok(&mut a, "SELECT nextval('sq')"), ["7"]);
    ok(&mut a, "COMMIT");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_cursor_opened_in_the_undone_part_is_closed() {
    let (mut child, mut a) = start(&unique_dir());
    ok(&mut a, "CREATE TABLE t (i int)");
    ok(&mut a, "INSERT INTO t VALUES (1)");
    ok(&mut a, "BEGIN");
    ok(&mut a, "DECLARE before CURSOR FOR SELECT i FROM t");
    let since = "DECLARE c refcursor := 'since'; BEGIN OPEN c FOR SELECT i FROM t; END";
    ok(&mut a, &undone(since));
    assert_eq!(ok(&mut a, "SELECT name FROM pg_cursors"), ["before"]);
    assert_eq!(ok(&mut a, "FETCH before"), ["1"]);
    ok(&mut a, "COMMIT");
    child.kill().unwrap();
    child.wait().unwrap();
}

/// COPY FREEZE needs a table new in the transaction: a TRUNCATE undone does
/// not make it so, and takes that from a table truncated before.
#[test]
fn a_table_truncated_in_the_undone_part_is_not_new() {
    let (mut child, mut a) = start(&unique_dir());
    ok(&mut a, "CREATE TABLE t (i int)");
    let kept = "DO $$ BEGIN BEGIN TRUNCATE t; EXCEPTION WHEN OTHERS THEN NULL; END; END $$";
    for (before, block, new) in [
        ("SELECT 1", undone("TRUNCATE t"), false),
        ("TRUNCATE t", undone("TRUNCATE t"), false),
        ("TRUNCATE t", undone("PERFORM 1"), true),
        ("SELECT 1", kept.to_string(), true),
    ] {
        ok(&mut a, "BEGIN");
        ok(&mut a, before);
        ok(&mut a, &block);
        let (r, _) = copy(&mut a, "COPY t FROM STDIN (FREEZE)", "5");
        match r {
            Ok(tag) => assert!(new && tag == "COPY 1", "{before}, {block}: {tag}"),
            Err(e) => assert!(!new && e.starts_with("55000"), "{before}, {block}: {e}"),
        }
        ok(&mut a, "ROLLBACK");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

/// The savepoint is older than the block's first DDL, or younger.
#[test]
fn a_role_undone_by_rollback_to() {
    let dir = unique_dir();
    let (child, mut a) = start(&dir);
    for (first, role) in [("SELECT 1", "early"), ("CREATE TABLE z (i int)", "late")] {
        ok(&mut a, "BEGIN");
        ok(&mut a, first);
        ok(&mut a, "SAVEPOINT s");
        ok(&mut a, &format!("CREATE ROLE {role}"));
        ok(&mut a, "ROLLBACK TO s");
        ok(&mut a, "COMMIT");
    }
    let mut child = across_restarts(&dir, child, |s| {
        let left = "SELECT count(*) FROM pg_roles WHERE rolname IN ('early', 'late')";
        assert_eq!(ok(s, left), ["0"]);
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_materialized_view_does_not_see_rows_undone() {
    let (mut child, mut a) = start(&unique_dir());
    ok(&mut a, "CREATE TABLE t (i int)");
    ok(&mut a, "INSERT INTO t VALUES (1)");
    let view = "CREATE MATERIALIZED VIEW v AS SELECT count(*) AS n, sum(i) AS s FROM t";
    ok(&mut a, view);
    ok(&mut a, "REFRESH MATERIALIZED VIEW v");
    ok(&mut a, "BEGIN");
    ok(&mut a, "INSERT INTO t VALUES (10)");
    ok(&mut a, &undone("INSERT INTO t VALUES (100)"));
    ok(&mut a, "INSERT INTO t VALUES (1000)");
    ok(&mut a, "COMMIT");
    ok(&mut a, "REFRESH MATERIALIZED VIEW v");
    assert_eq!(ok(&mut a, "SELECT n, s FROM v"), ["3|1011"]);
    child.kill().unwrap();
    child.wait().unwrap();
}

/// Another session commits after the savepoint, the block sees it, and goes
/// back: the next statement looks again for what was committed.
#[test]
fn what_others_commit_since_the_savepoint_is_seen_after_it() {
    for (level, seen) in LEVELS
        .into_iter()
        .zip([["1", "2", "3"].as_slice(), &["1", "2"]])
    {
        let dir = unique_dir();
        let (child, mut a) = start(&dir);
        ok(&mut a, "CREATE TABLE t (i int)");
        ok(&mut a, "INSERT INTO t VALUES (1), (2)");
        ok(&mut a, level);
        ok(&mut a, "CREATE TABLE z (i int)");
        ok(&mut a, "DECLARE c CURSOR FOR SELECT i FROM t ORDER BY i");
        assert_eq!(ok(&mut a, "FETCH c"), ["1"]);
        ok(&mut a, "SAVEPOINT s");
        ok(&mut reconnect(&dir), "INSERT INTO t VALUES (3)");
        let rows = "SELECT i FROM t ORDER BY i";
        assert_eq!(ok(&mut a, rows), seen, "{level}, before");
        ok(&mut a, "INSERT INTO t VALUES (9)");
        ok(&mut a, "ROLLBACK TO s");
        assert_eq!(ok(&mut a, rows), seen, "{level}, after");
        assert_eq!(ok(&mut a, "FETCH ALL c"), ["2"], "{level}");
        ok(&mut a, "INSERT INTO t VALUES (4)");
        ok(&mut a, "COMMIT");
        let mut child = across_restarts(&dir, child, |s| {
            assert_eq!(ok(s, rows), ["1", "2", "3", "4"], "{level}");
        });
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

/// A DELETE still open when a block commits that went back to a savepoint
/// and wrote to the table: it is not lost.
#[test]
fn a_change_still_open_beside_an_undo_is_kept() {
    for (key, level) in ["", " PRIMARY KEY"]
        .into_iter()
        .flat_map(|k| LEVELS.map(|l| (k, l)))
    {
        let dir = unique_dir();
        let (child, mut a) = start(&dir);
        ok(&mut a, &format!("CREATE TABLE t (i int{key})"));
        ok(&mut a, "INSERT INTO t VALUES (1)");
        let mut b = reconnect(&dir);
        for sql in [level, "CREATE TABLE z (i int)", "SAVEPOINT s"] {
            ok(&mut a, sql);
        }
        for sql in [
            "INSERT INTO z VALUES (1)",
            "ROLLBACK TO s",
            "INSERT INTO t VALUES (2)",
        ] {
            ok(&mut a, sql);
        }
        ok(&mut b, "BEGIN");
        ok(&mut b, "DELETE FROM t WHERE i = 1");
        ok(&mut a, "COMMIT");
        ok(&mut b, "COMMIT");
        let mut child = across_restarts(&dir, child, |s| {
            let rows = ok(s, "SELECT i FROM t ORDER BY i");
            assert_eq!(rows, ["2"], "{level}{key}");
        });
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

/// PostgreSQL sends a notice when it is raised: what is undone afterwards
/// does not take it back.
#[test]
fn a_notice_of_what_is_undone_is_sent() {
    let (mut child, mut a) = start(&unique_dir());
    let notices = |a: &mut _, sql: &str| -> Vec<String> {
        (query(a, sql).iter().filter(|m| m.ty == b'N'))
            .filter_map(|m| field(&m.body, b'M'))
            .collect()
    };
    ok(&mut a, "BEGIN");
    ok(&mut a, "CREATE TABLE z (i int)");
    ok(&mut a, "SAVEPOINT s");
    assert_eq!(notices(&mut a, &undone("RAISE NOTICE 'said'")), ["said"]);
    let fails = "DO $$ BEGIN RAISE NOTICE 'said'; RAISE EXCEPTION 'x'; END $$";
    assert_eq!(notices(&mut a, fails), ["said"]);
    assert_eq!(notices(&mut a, "ROLLBACK TO s"), [""; 0]);
    let raised = "DO $$ BEGIN RAISE NOTICE 'said'; END $$";
    assert_eq!(notices(&mut a, raised), ["said"]);
    ok(&mut a, "ROLLBACK");
    child.kill().unwrap();
    child.wait().unwrap();
}
