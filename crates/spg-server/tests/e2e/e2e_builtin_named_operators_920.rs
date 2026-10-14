//! 9.2.0 — an operator made under a built-in operator's name (`+`, `=`,
//! `||`, prefix `-`) answers where its operand types fit it exactly and no
//! built-in operator's do, as on PostgreSQL 18.6: `'ok'::mood + 'bad'::mood`
//! and `'x'::text || 5` call the user function, `1 + 2` stays the built-in
//! one (pg_catalog comes first), and `OPERATOR(public.+)` names the user
//! one. SPG answered every such expression with the built-in operator.

use crate::e2e_drop_column_920::{across_restarts, one, reconnect, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_user_operator_under_a_built_in_name_answers_its_own_types() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE mood AS ENUM ('ok', 'bad')",
        "CREATE FUNCTION mood_plus(mood, mood) RETURNS text LANGUAGE sql \
         AS $$ SELECT $1::text || '+' || $2::text $$",
        "CREATE OPERATOR + (LEFTARG = mood, RIGHTARG = mood, FUNCTION = mood_plus)",
        "CREATE TABLE t (a mood, b mood, n int)",
        "INSERT INTO t VALUES ('ok', 'bad', 1), ('bad', 'bad', 2)",
        "CREATE TABLE u (n int)",
        "INSERT INTO u VALUES (1), (2)",
        "CREATE FUNCTION mood_eq(mood, int) RETURNS bool LANGUAGE sql \
         AS $$ SELECT ($1::text = 'ok') = ($2 = 1) $$",
        "CREATE OPERATOR = (LEFTARG = mood, RIGHTARG = int, FUNCTION = mood_eq)",
        "CREATE FUNCTION mood_neg(mood) RETURNS text LANGUAGE sql \
         AS $$ SELECT 'not ' || $1::text $$",
        "CREATE OPERATOR - (RIGHTARG = mood, FUNCTION = mood_neg)",
        "CREATE FUNCTION txt_cat(text, int) RETURNS text LANGUAGE sql \
         AS $$ SELECT concat($1, '#', $2) $$",
        "CREATE OPERATOR || (LEFTARG = text, RIGHTARG = int, FUNCTION = txt_cat)",
        "CREATE FUNCTION int_cat(int, int) RETURNS int LANGUAGE sql AS $$ SELECT 99 $$",
        "CREATE OPERATOR + (LEFTARG = int, RIGHTARG = int, FUNCTION = int_cat)",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(
            one(
                s,
                "SELECT 'ok'::mood + 'bad'::mood, - 'ok'::mood, 'x'::text || 5, \
                 'a'::text || 'b', 1 + 2, 1 OPERATOR(public.+) 2"
            ),
            "ok+bad|not ok|x#5|ab|3|99"
        );
        assert_eq!(
            ok(s, "SELECT a + b FROM t ORDER BY 1"),
            ["bad+bad", "ok+bad"]
        );
        assert_eq!(ok(s, "SELECT a = 1 FROM t ORDER BY 1"), ["f", "t"]);
        assert_eq!(one(s, "SELECT count(*) FROM t WHERE a = 1"), "1");
        // inside a compiled predicate, and in a join condition naming the
        // column by its table
        assert_eq!(one(s, "SELECT count(*) FROM t WHERE a + b = 'ok+bad'"), "1");
        assert_eq!(
            one(s, "SELECT u.n FROM t JOIN u ON t.n = u.n AND t.a = 1"),
            "1"
        );
        // the built-in enum comparison is not taken over
        assert_eq!(ok(s, "SELECT a < b FROM t ORDER BY 1"), ["f", "t"]);
    });
    let mut s = reconnect(&dir);
    let r = refused(&mut s, "SELECT 'ok'::mood * 'bad'::mood");
    assert_eq!(r.0, "42883");
    child.kill().unwrap();
    child.wait().unwrap();
}
