//! 9.2.0 — over the wire, a cursor reads the table it was opened on: not
//! the one its name reaches at the FETCH, for a role that has no right on
//! either, and not less when another session's commit moves the number of a
//! table its transaction made. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{across_restarts, err, one, reconnect, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_role_without_rights_reads_no_namesake() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "CREATE SCHEMA own",
        "CREATE TABLE own.u (w text)",
        "INSERT INTO own.u VALUES ('own-1'), ('own-2'), ('own-3')",
        "CREATE TABLE public.u (w text)",
        "INSERT INTO public.u VALUES ('public-1'), ('public-2'), ('public-3')",
        "CREATE ROLE cb_reader",
        "CREATE ROLE cb_other",
        "GRANT USAGE ON SCHEMA own TO cb_reader",
        "GRANT SELECT ON own.u TO cb_reader",
        "REVOKE ALL ON public.u FROM PUBLIC",
        "GRANT USAGE ON SCHEMA public TO cb_reader, cb_other",
    ] {
        ok(&mut s, sql);
    }
    for change in [
        &["SET search_path = public"][..],
        &["RESET ROLE", "SET ROLE cb_other"],
        &[
            "RESET ROLE",
            "SET ROLE cb_other",
            "SET search_path = public",
        ],
    ] {
        for sql in [
            "SET search_path = own, public",
            "SET ROLE cb_reader",
            "BEGIN",
            "DECLARE c CURSOR FOR SELECT w FROM u",
        ] {
            ok(&mut s, sql);
        }
        assert_eq!(one(&mut s, "FETCH 1 FROM c"), "own-1", "{change:?}");
        for sql in change {
            ok(&mut s, sql);
        }
        assert_eq!(one(&mut s, "FETCH ALL FROM c"), "own-2,own-3", "{change:?}");
        let denied = err(&mut s, "SELECT w FROM public.u");
        assert!(denied.contains("permission denied for table u"), "{denied}");
        ok(&mut s, "ROLLBACK");
        ok(&mut s, "RESET ROLE");
    }
    // PostgreSQL refuses the DROP with 55006
    ok(&mut s, "BEGIN");
    ok(&mut s, "DECLARE c CURSOR FOR SELECT w FROM own.u");
    ok(&mut s, "DROP TABLE own.u");
    let gone = err(&mut s, "FETCH 1 FROM c");
    assert_eq!(gone, "42P01 relation \"u\" does not exist");
}

#[test]
fn a_table_its_transaction_made_is_read_on_after_another_commit() {
    let dir = unique_dir();
    let (child, mut a) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    let mut b = reconnect(&dir);
    for sql in [
        "BEGIN",
        "CREATE TABLE mine (id int, w text)",
        "INSERT INTO mine VALUES (1, 'a'), (2, 'b'), (3, 'c')",
        "DECLARE c CURSOR FOR SELECT w FROM mine",
    ] {
        ok(&mut a, sql);
    }
    assert_eq!(one(&mut a, "FETCH 1 FROM c"), "a");
    ok(&mut b, "CREATE TABLE theirs (id int, w text)");
    ok(&mut b, "INSERT INTO theirs VALUES (1, 't')");
    assert_eq!(one(&mut a, "SELECT w FROM theirs"), "t");
    let moved = "UPDATE mine SET w = 'x' WHERE CURRENT OF c RETURNING id";
    assert_eq!(one(&mut a, moved), "1");
    assert_eq!(one(&mut a, "FETCH 2 FROM c"), "b,c");
    ok(&mut a, "COMMIT");
    assert_eq!(one(&mut b, "SELECT w FROM mine ORDER BY id"), "x,b,c");
    assert_eq!(one(&mut b, "SELECT w FROM theirs"), "t");
}

/// Another session's table has the name and the number of the one the
/// rollback took back. PostgreSQL closes the cursor (34000).
#[test]
fn a_rollback_does_not_leave_the_cursor_on_anothers_table() {
    let dir = unique_dir();
    let (child, mut a) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    let mut b = reconnect(&dir);
    for (name, before) in [
        ("sp", &[][..]),
        ("sq", &["CREATE TABLE earlier (w text)"][..]),
    ] {
        ok(&mut a, "BEGIN");
        for sql in before {
            ok(&mut a, sql);
        }
        ok(&mut a, "SAVEPOINT s");
        ok(&mut a, &format!("CREATE TABLE {name} (w text)"));
        ok(
            &mut a,
            &format!("DECLARE c CURSOR FOR SELECT w FROM {name}"),
        );
        // a table before it when A made one, so that both have one number
        for sql in before {
            ok(&mut b, &sql.replace("earlier", "theirs"));
        }
        ok(&mut b, &format!("CREATE TABLE {name} (w text)"));
        ok(&mut b, &format!("INSERT INTO {name} VALUES ('t')"));
        ok(&mut a, "ROLLBACK TO s");
        let gone = err(&mut a, "FETCH ALL FROM c");
        assert_eq!(gone, format!("42P01 relation \"{name}\" does not exist"));
        ok(&mut a, "ROLLBACK");
    }
}

/// `mine` has another number once B's commit is taken in, and its first
/// again after the rollback. The cursor was open before the savepoint.
#[test]
fn a_rollback_keeps_the_cursors_open_before_the_savepoint() {
    let dir = unique_dir();
    let (child, mut a) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    let mut b = reconnect(&dir);
    for (n, (declare, since)) in [
        ("SELECT id FROM mine", &[][..]),
        ("SELECT id FROM mine ORDER BY id", &[][..]),
        ("SELECT id FROM mine", &["DROP TABLE mine"][..]),
        (
            "SELECT id FROM mine",
            &["ALTER TABLE mine RENAME TO other"][..],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        for sql in [
            "BEGIN",
            "CREATE TABLE mine (id int, w text)",
            "INSERT INTO mine VALUES (1, 'a'), (2, 'b'), (3, 'c')",
            &format!("DECLARE c CURSOR FOR {declare}"),
        ] {
            ok(&mut a, sql);
        }
        assert_eq!(one(&mut a, "FETCH 1 FROM c"), "1", "{n}");
        ok(&mut a, "SAVEPOINT s");
        for sql in since {
            ok(&mut a, sql);
        }
        for round in 0..2 {
            ok(&mut b, &format!("CREATE TABLE theirs_{n}_{round} (id int)"));
            assert_eq!(one(&mut a, "SELECT 1"), "1", "{n}");
            ok(&mut a, "ROLLBACK TO s");
        }
        let on_it = "UPDATE mine SET w = 'x' WHERE CURRENT OF c RETURNING id";
        assert_eq!(one(&mut a, on_it), "1", "{n}");
        assert_eq!(one(&mut a, "FETCH 2 FROM c"), "2,3", "{n}");
        // a second transaction's commit moves the number put back
        ok(&mut b, &format!("CREATE TABLE theirs_{n} (id int)"));
        let last = "SELECT w FROM mine ORDER BY id";
        assert_eq!(one(&mut a, last), "x,b,c", "{n}");
        ok(&mut a, "MOVE FIRST FROM c");
        assert_eq!(one(&mut a, on_it), "1", "{n}");
        ok(&mut a, "ROLLBACK");
    }
}

/// The log holds the DECLARE and the statements after it, and not the FETCH
/// that had read the rows: run again, a motion of theirs needs rows of a
/// table no longer there.
#[test]
fn a_motion_after_the_table_went_does_not_cost_the_transaction_at_recovery() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE kept (w text)");
    ok(
        &mut s,
        "CREATE FUNCTION opened(t text) RETURNS refcursor LANGUAGE plpgsql AS $$DECLARE \
         x refcursor := 'c'; BEGIN OPEN x FOR EXECUTE 'SELECT w FROM ' || t; RETURN x; END$$",
    );
    let routine = |motion: &str, w: &str| {
        format!(
            "DO $$DECLARE x refcursor := 'c'; r record; BEGIN {motion}; \
             INSERT INTO kept VALUES ('{w}'); END$$"
        )
    };
    let dropped = "DROP TABLE u";
    let rename = "ALTER TABLE u RENAME TO u_old";
    let declare = "DECLARE c CURSOR FOR SELECT w FROM u";
    let from_function = "SELECT opened('u')";
    for (open, change, motion) in [
        (declare, dropped, String::from("MOVE 1 FROM c")),
        (declare, dropped, routine("FETCH x INTO r", "fetch")),
        (declare, rename, routine("FETCH x INTO r", "renamed")),
        (declare, dropped, routine("MOVE x", "move")),
        (
            from_function,
            dropped,
            routine("FETCH x INTO r", "refcursor"),
        ),
    ] {
        ok(&mut s, "CREATE TABLE u (w text)");
        ok(&mut s, "INSERT INTO u VALUES ('1'), ('2')");
        ok(&mut s, "BEGIN");
        ok(&mut s, open);
        assert_eq!(one(&mut s, "FETCH ALL FROM c"), "1,2");
        for sql in [
            change,
            &motion,
            "INSERT INTO kept VALUES ('after')",
            "COMMIT",
        ] {
            ok(&mut s, sql);
        }
    }
    // the block's own cursor, whose error a clause of it caught
    ok(&mut s, "CREATE TABLE u (w text)");
    ok(&mut s, "INSERT INTO u VALUES ('1'), ('2')");
    ok(
        &mut s,
        "DO $$DECLARE x refcursor; r record; BEGIN OPEN x FOR SELECT w FROM u; DROP TABLE u; \
         BEGIN FETCH x INTO r; INSERT INTO kept VALUES ('read'); \
         EXCEPTION WHEN undefined_table THEN INSERT INTO kept VALUES ('caught'); END; END$$",
    );
    let child = across_restarts(&dir, child, |s| {
        let want = "after,fetch,after,renamed,after,move,after,refcursor,after,caught";
        assert_eq!(one(s, "SELECT w FROM kept"), want);
        assert!(err(s, "SELECT w FROM u").contains("42P01"));
    });
    drop(crate::common::ChildGuard(child));
}
