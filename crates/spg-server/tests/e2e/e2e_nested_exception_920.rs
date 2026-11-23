//! 9.2.0 — an EXCEPTION clause takes back what its block wrote before a
//! block nested in it that has one too; only what came after that block
//! was taken back. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_handler_takes_back_its_whole_block() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE ns (a int)");
    ok(
        &mut s,
        "CREATE FUNCTION nf(n int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN \
         INSERT INTO ns VALUES (n); \
         BEGIN INSERT INTO ns VALUES (n + 1); RAISE division_by_zero; \
         EXCEPTION WHEN division_by_zero THEN NULL; END; \
         INSERT INTO ns VALUES (n + 2); IF n = 10 THEN RAISE EXCEPTION 'x'; END IF; RETURN n; \
         EXCEPTION WHEN OTHERS THEN RETURN -1; END $$",
    );
    for sql in [
        // the inner block is left with what it wrote
        "DO $$ BEGIN INSERT INTO ns VALUES (100); \
         BEGIN INSERT INTO ns VALUES (101); EXCEPTION WHEN OTHERS THEN NULL; END; \
         RAISE EXCEPTION 'x'; EXCEPTION WHEN OTHERS THEN NULL; END $$",
        // with an error another block's handler answers
        "DO $$ BEGIN BEGIN INSERT INTO ns VALUES (110); \
         BEGIN INSERT INTO ns VALUES (111); RAISE unique_violation; \
         EXCEPTION WHEN division_by_zero THEN NULL; END; \
         EXCEPTION WHEN unique_violation THEN NULL; END; END $$",
        // by a jump
        "DO $$ BEGIN BEGIN INSERT INTO ns VALUES (120); \
         <<b>> BEGIN INSERT INTO ns VALUES (121); EXIT b; EXCEPTION WHEN OTHERS THEN NULL; END; \
         RAISE EXCEPTION 'x'; EXCEPTION WHEN OTHERS THEN NULL; END; END $$",
        "DO $$ BEGIN FOR i IN 1..2 LOOP BEGIN INSERT INTO ns VALUES (i + 200); \
         BEGIN INSERT INTO ns VALUES (i + 210); EXCEPTION WHEN OTHERS THEN NULL; END; \
         IF i = 2 THEN RAISE EXCEPTION 'x'; END IF; \
         EXCEPTION WHEN OTHERS THEN NULL; END; END LOOP; END $$",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT nf(1) || ' ' || nf(10)"), "1 -1");
    let child = across_restarts(&dir, child, |s| {
        assert_eq!(
            one(s, "SELECT string_agg(a::text, ',' ORDER BY a) FROM ns"),
            "1,3,201,211"
        );
    });
    let _guard = crate::common::ChildGuard(child);
}
