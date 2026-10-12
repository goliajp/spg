//! 9.2.0 — a DO block that assigns to a name no scope around it declares
//! (`:=`, `SELECT … INTO`, `FOREACH`) is refused before it runs, with
//! 42601 and the position of that name, as PostgreSQL 18.6 compiles it. A
//! record's field and a block or loop label's variable are known through
//! their first part. SPG checked only CREATE FUNCTION and ran the block.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_do_block_assigns_known_variables() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE t (a int)");
    for (sql, msg, at) in [
        (
            "DO $$ BEGIN zz := 1; END $$",
            "\"zz\" is not a known variable",
            "zz :=",
        ),
        (
            "DO $$ BEGIN SELECT 1 INTO zz; END $$",
            "\"zz\" is not a known variable",
            "zz;",
        ),
        (
            "DO $$ BEGIN INSERT INTO t VALUES (1); DECLARE x int; BEGIN END; x := 1; END $$",
            "\"x\" is not a known variable",
            "x := 1",
        ),
        (
            "DO $$ BEGIN zz.f := 1; END $$",
            "\"zz.f\" is not a known variable",
            "zz.f",
        ),
        (
            "DO $$ BEGIN FOREACH zz IN ARRAY ARRAY[1] LOOP END LOOP; END $$",
            "loop variable of FOREACH must be a known variable or list of variables",
            "zz IN",
        ),
        (
            "DO $$\nDECLARE\n  a int;\nBEGIN\n  a := 1;\n  qq := 2;\nEND $$",
            "\"qq\" is not a known variable",
            "qq :=",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some("42601"), "{sql}");
        assert_eq!(field(&e.body, b'M').as_deref(), Some(msg), "{sql}");
        let want = sql[..sql.find(at).unwrap()].chars().count() + 1;
        assert_eq!(field(&e.body, b'P'), Some(want.to_string()), "{sql}");
    }
    // refused before any of it ran
    assert_eq!(
        crate::e2e_drop_column_920::one(&mut s, "SELECT count(*) FROM t"),
        "0"
    );
    for sql in [
        "DO $$ DECLARE r record; BEGIN SELECT 1 AS f INTO r; r.f := 2; END $$",
        "DO $$ <<blk>> DECLARE x int; BEGIN blk.x := 1; END $$",
        "DO $$ BEGIN <<lp>> FOR i IN 1..2 LOOP lp.i := 5; END LOOP; END $$",
        "DO $$ BEGIN found := true; END $$",
    ] {
        ok(&mut s, sql);
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
