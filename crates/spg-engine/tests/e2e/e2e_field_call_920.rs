//! 9.2.0 — `f(x)`, where the FROM item `x` has a column `f` and no function
//! takes `x`'s row, is that column, as on PostgreSQL 18.6 (SPG answered
//! `function f(unknown) does not exist`). A built-in takes a row only
//! through `record` or a polymorphic argument, so `upper(b)` is the column
//! `b.upper` while `to_json(b)` and `count(b)` stay calls. Whether `f(x)`
//! and `x.f` are calls is decided again after CREATE and DROP FUNCTION:
//! a cached plan kept the first answer. An index's name takes no schema.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_call_no_function_takes_reads_the_column() {
    let mut e = Engine::new();
    for (sql, want) in [
        ("CREATE TABLE fa (id int, pv text, upper text)", ""),
        ("INSERT INTO fa VALUES (1, 'x', 'u'), (2, 'y', 'w')", ""),
        ("CREATE TABLE fb (b int, pv text)", ""),
        ("INSERT INTO fb VALUES (7, 'q')", ""),
        ("SELECT pv(b) FROM fa b ORDER BY 1", "x\ny"),
        ("SELECT id(fa), pv(fa) FROM fa ORDER BY 1", "1|x\n2|y"),
        ("SELECT upper(b) FROM fa b ORDER BY 1", "u\nw"),
        ("SELECT count(*) FROM fa b WHERE pv(b) = 'y'", "1"),
        ("SELECT id(b) FROM fa b ORDER BY pv(b) DESC", "2\n1"),
        (
            "SELECT to_json(b) FROM fa b WHERE id = 1",
            "{\"id\":1,\"pv\":\"x\",\"upper\":\"u\"}",
        ),
        ("SELECT count(b) FROM fa b", "2"),
        // `b` is fb's column before it is the row
        (
            "SELECT pv(b) FROM fb b",
            "ERROR:  42883: function pv(integer) does not exist\n\
             HINT:  No function matches the given name and argument types. You might need to add explicit type casts.",
        ),
        (
            "CREATE INDEX public.ix ON fa (id)",
            "ERROR:  42601: syntax error at or near \".\"",
        ),
        (
            "CREATE INDEX pg_temp.ix ON fa (id)",
            "ERROR:  42601: syntax error at or near \".\"",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}

#[test]
fn a_cached_plan_follows_create_and_drop_function() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE fa (id int, pv text)",
        "INSERT INTO fa VALUES (1, 'x')",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    let mut prepared = |e: &mut Engine, sql: &str| e.prepare_cached(sql).unwrap().to_string();
    let field = "SELECT pv(b) FROM fa b";
    let attr = "SELECT b.zz FROM fa b";
    assert_eq!(prepared(&mut e, field), "SELECT b.pv FROM fa AS b");
    assert_eq!(prepared(&mut e, attr), "SELECT b.zz FROM fa AS b");
    for sql in [
        "CREATE FUNCTION pv(fa) RETURNS text LANGUAGE sql AS 'select ''fn'''",
        "CREATE FUNCTION zz(fa) RETURNS text LANGUAGE sql AS 'select ''zz'''",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    assert_eq!(prepared(&mut e, field), "SELECT pv(b) FROM fa AS b");
    assert_eq!(prepared(&mut e, attr), "SELECT zz(b) FROM fa AS b");
    assert_eq!(run(&mut e, "DROP FUNCTION pv(fa)"), "");
    assert_eq!(prepared(&mut e, field), "SELECT b.pv FROM fa AS b");
}
