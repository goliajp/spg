//! 9.2.0 — an arithmetic, bitwise or prefix operator over an enum is
//! refused before any row is read, naming the enum, as on PostgreSQL
//! 18.6: `'ok'::mood + 1` is `operator does not exist: mood + integer`.
//! SPG named the label's text (`text + integer`), and answered over an
//! empty table or a NULL operand. Comparisons and `||` stay answered, and
//! a user operator of that name takes the expression.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_enum_operand_is_named_where_no_operator_takes_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE mood AS ENUM ('ok', 'bad')",
        "CREATE SCHEMA s2",
        "CREATE TYPE s2.feel AS ENUM ('x')",
        "CREATE TABLE t (a mood, n int, f s2.feel)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, detail) in [
        ("SELECT 'ok'::mood * 'bad'::mood", "mood * mood"),
        ("SELECT 'ok'::mood + 'x'", "mood + unknown"),
        ("SELECT 'ok'::mood - NULL", "mood - unknown"),
        ("SELECT 1.5 / 'ok'::mood", "numeric / mood"),
        ("SELECT a % n FROM t", "mood % integer"),
        ("SELECT a & 1 FROM t", "mood & integer"),
        ("SELECT count(*) FROM t WHERE a + 1 > 0", "mood + integer"),
        ("SELECT f + 1 FROM t", "s2.feel + integer"),
        ("SELECT ARRAY['ok'::mood] + 1", "mood[] + integer"),
        ("SELECT - a FROM t", "- mood"),
        ("SELECT ~ a FROM t", "~ mood"),
    ] {
        let r = refused(&mut s, sql);
        assert_eq!(
            (r.0.as_str(), r.1.as_str()),
            (
                "42883",
                format!("operator does not exist: {detail}").as_str()
            ),
            "{sql}"
        );
    }
    // with its schema on the path the enum is named bare
    ok(&mut s, "SET search_path = s2, public");
    let r = refused(&mut s, "SELECT f + 1 FROM t");
    assert_eq!(r.1, "operator does not exist: feel + integer");
    ok(&mut s, "SET search_path = public");
    ok(&mut s, "INSERT INTO t VALUES ('ok', 1, 'x')");
    assert_eq!(one(&mut s, "SELECT a || 'x', a < 'bad' FROM t"), "okx|t");
    ok(
        &mut s,
        "CREATE FUNCTION mood_plus(mood, int) RETURNS int LANGUAGE sql AS $$ SELECT $2 + 10 $$",
    );
    ok(
        &mut s,
        "CREATE OPERATOR + (LEFTARG = mood, RIGHTARG = int, FUNCTION = mood_plus)",
    );
    assert_eq!(one(&mut s, "SELECT a + 1 FROM t"), "11");
    child.kill().unwrap();
    child.wait().unwrap();
}
