//! 9.2.0 — a block's or loop's label qualifies the variables it declares,
//! as on PostgreSQL 18.6: `blk.x`, `lp.i`, and a function's name before
//! its parameters (`fq.a`). An inner block that declares the name again
//! hides the variable, which the label still reaches. SPG read `blk.x` as
//! a table (`missing FROM-clause entry for table "blk"`) and stored
//! `blk.x := 1` as a record field, leaving `x` NULL.

use crate::e2e_copy_903::{ok, rows, run};
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_label_qualifies_its_variables() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE t (a int)");
    ok(&mut s, "INSERT INTO t VALUES (5)");
    ok(
        &mut s,
        "CREATE FUNCTION fq(a int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN fq.a * 2; END $$",
    );
    ok(
        &mut s,
        "CREATE FUNCTION fq2(a int) RETURNS int LANGUAGE plpgsql \
         AS $$ DECLARE b int := 1; BEGIN RETURN fq2.a + b; END $$",
    );
    assert_eq!(rows(&mut s, "SELECT fq(3), fq2(3)"), "6|4\n");
    for (sql, want) in [
        (
            "DO $$ <<blk>> DECLARE x int; BEGIN blk.x := 1; RAISE NOTICE '%', x; END $$",
            &["1"][..],
        ),
        (
            "DO $$ <<blk>> DECLARE x int := 4; BEGIN RAISE NOTICE '%', blk.x + 1; END $$",
            &["5"][..],
        ),
        (
            "DO $$ <<outer_b>> DECLARE x int := 1; BEGIN DECLARE x int := 2; BEGIN \
             RAISE NOTICE '% %', x, outer_b.x; outer_b.x := 9; END; RAISE NOTICE '%', x; END $$",
            &["2 1", "9"][..],
        ),
        (
            "DO $$ BEGIN <<lp>> FOR i IN 1..2 LOOP RAISE NOTICE '%', lp.i; END LOOP; END $$",
            &["1", "2"][..],
        ),
        (
            "DO $$ <<blk>> DECLARE a int := 1; BEGIN \
             RAISE NOTICE '%', (SELECT count(*) FROM t WHERE t.a > blk.a); END $$",
            &["1"][..],
        ),
    ] {
        let r = run(&mut s, sql, "");
        assert!(r.error.is_none(), "{sql}: {:?}", r.error);
        assert_eq!(r.notices, want, "{sql}");
    }
    let sql = "DO $$ <<blk>> DECLARE x int; BEGIN blk.y := 1; END $$";
    let msgs = query(&mut s, sql);
    let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
    assert_eq!(
        field(&e.body, b'M').as_deref(),
        Some("\"blk.y\" is not a known variable")
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
