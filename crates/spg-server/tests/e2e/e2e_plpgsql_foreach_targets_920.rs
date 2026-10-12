//! 9.2.0 — `FOREACH a, b IN ARRAY …` takes each element's fields in order
//! into the variables, as on PostgreSQL 18.6: fields past the list are
//! dropped, variables past the fields set NULL, and an element that is not
//! a row is refused. SPG refused the list as a syntax error.

use crate::e2e_copy_903::{ok, run};
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn foreach_spreads_a_row_over_its_variables() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TYPE pr AS (k int, v text)");
    ok(&mut s, "CREATE TYPE p3 AS (k int, v text, w int)");
    for (sql, want) in [
        (
            "DO $$ DECLARE a int; b text; BEGIN FOREACH a, b IN ARRAY \
             ARRAY[ROW(1,'x')::pr, ROW(2,'y')::pr] LOOP RAISE NOTICE '% %', a, b; END LOOP; END $$",
            &["1 x", "2 y"][..],
        ),
        (
            "DO $$ DECLARE a int; b text; BEGIN FOREACH a, b IN ARRAY ARRAY[ROW(1,'x',9)::p3] \
             LOOP RAISE NOTICE '% %', a, b; END LOOP; END $$",
            &["1 x"][..],
        ),
        (
            "DO $$ DECLARE a int; b text; c int; d int; BEGIN FOREACH a, b, c, d IN ARRAY \
             ARRAY[ROW(1,'x',9)::p3] LOOP RAISE NOTICE '% % % %', a, b, c, d; END LOOP; END $$",
            &["1 x 9 <NULL>"][..],
        ),
    ] {
        let r = run(&mut s, sql, "");
        assert!(r.error.is_none(), "{sql}: {:?}", r.error);
        assert_eq!(r.notices, want, "{sql}");
    }
    for (sql, msg) in [
        (
            "DO $$ DECLARE a int; b text; BEGIN FOREACH a, b IN ARRAY ARRAY[1, 2] LOOP NULL; END LOOP; END $$",
            "cannot assign non-composite value to a row variable",
        ),
        (
            "DO $$ DECLARE a int; BEGIN FOREACH a, zz IN ARRAY ARRAY[ROW(1,'x')::pr] LOOP NULL; END LOOP; END $$",
            "\"zz\" is not a known variable",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'M').as_deref(), Some(msg), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
