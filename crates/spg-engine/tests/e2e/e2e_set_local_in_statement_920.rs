//! 9.2.0 — `SET LOCAL` in a function with no SET clause, called outside a
//! transaction block. PostgreSQL 18.6 runs the statement in an implicit
//! transaction the setting lasts until, and warns of nothing; SPG warned
//! "can only be used in transaction blocks" and put the setting back when
//! the function returned. A setting the statement reads is read in its
//! turn, before or after the call. Expected values are PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn set_local_lasts_the_statement() {
    let mut e = Engine::new();
    for sql in [
        "CREATE FUNCTION c3() RETURNS text LANGUAGE plpgsql AS \
         $$ BEGIN SET LOCAL work_mem = '8MB'; RETURN current_setting('work_mem'); END $$",
        "CREATE FUNCTION c4() RETURNS text LANGUAGE plpgsql SET work_mem = '2MB' AS \
         $$ BEGIN SET LOCAL work_mem = '8MB'; RETURN current_setting('work_mem'); END $$",
    ] {
        e.execute(sql).unwrap();
    }
    let _ = e.take_notices();
    // and says nothing
    assert_eq!(run(&mut e, "SELECT c3()"), "8MB");
    assert!(e.take_notices().is_empty());
    for (sql, want) in [
        ("SELECT current_setting('work_mem')", "4MB"),
        ("SELECT c3(), current_setting('work_mem')", "8MB|8MB"),
        ("SELECT current_setting('work_mem')", "4MB"),
        ("SELECT current_setting('work_mem'), c3()", "4MB|8MB"),
        ("SELECT current_setting('work_mem')", "4MB"),
        // a function with settings of its own takes them all back
        ("SELECT c4(), current_setting('work_mem')", "8MB|4MB"),
        ("BEGIN", ""),
        ("SELECT c3(), current_setting('work_mem')", "8MB|8MB"),
        ("SELECT current_setting('work_mem')", "8MB"),
        ("ROLLBACK", ""),
        ("SELECT current_setting('work_mem')", "4MB"),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
