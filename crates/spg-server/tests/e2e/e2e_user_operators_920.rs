//! 9.2.0 — `CREATE OPERATOR` and `DROP OPERATOR` make and remove an
//! operator, as on PostgreSQL 18.6: `1 === 1` calls its function, binding
//! tighter than a comparison and looser than `+`; a prefix one (`~~~ 5`)
//! takes what follows up to a comparison. `pg_operator` and `regoperator`
//! name it, the function and types it depends on refuse to go without
//! CASCADE, and a missing one is refused by its operands. SPG accepted
//! both statements and did nothing, and read `===` as three `=`.

use crate::e2e_collations_920::notices;
use crate::e2e_drop_column_920::{across_restarts, one, reconnect, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn operator_declarations_reject_overlong_names_without_truncating() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE SCHEMA ops");
    ok(
        &mut s,
        "CREATE FUNCTION add_local(int, int) RETURNS int LANGUAGE sql AS $$ SELECT $1 + $2 $$",
    );
    let args = "(LEFTARG = int, RIGHTARG = int, FUNCTION = add_local)";
    let longest = "#".repeat(63);
    ok(&mut s, &format!("CREATE OPERATOR ops.{longest} {args}"));
    let too_long = format!("{longest}#");
    let error = refused(&mut s, &format!("CREATE OPERATOR ops.{too_long} {args}"));
    assert_eq!(error.0, "42601");
    assert_eq!(
        error.1,
        format!("operator too long at or near \"{too_long}\"")
    );
    assert_eq!(error.2.as_deref(), Some("21"));
    assert_eq!(
        refused(&mut s, &format!("CREATE OPERATOR ops.+++ {args}")).0,
        "42601"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn an_operator_can_call_builtin_integer_addition() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(
        &mut s,
        "CREATE OPERATOR ### (LEFTARG = int, RIGHTARG = int, FUNCTION = int4pl)",
    );
    assert_eq!(
        one(&mut s, "SELECT 3 ### 4, 1 ### '2', 5 ### NULL"),
        "7|3|NULL"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT oprleft, oprright, oprresult, oprcode::oid, oprcode \
             FROM pg_operator WHERE oprname = '###'"
        ),
        "23|23|23|177|int4pl"
    );
    assert_eq!(
        refused(
            &mut s,
            "CREATE OPERATOR #++ (LEFTARG = int, RIGHTARG = text, FUNCTION = int4pl)",
        )
        .0,
        "42883"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn qualified_builtin_operator_keeps_its_type_and_identity_after_reopen() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    ok(&mut s, "CREATE SCHEMA ops");
    ok(
        &mut s,
        "CREATE OPERATOR ops.#++ \
         (LEFTARG = integer, RIGHTARG = int4, PROCEDURE = pg_catalog.int4pl)",
    );
    let mut child = across_restarts(&dir, child, |s| {
        let query = "SELECT 2 OPERATOR(ops.#++) 8, 2 OPERATOR(ops.#++) NULL";
        assert_eq!(
            crate::e2e_range_arrays_920::described_oids(s, query),
            [23, 23]
        );
        assert_eq!(one(s, query), "10|NULL");
        assert_eq!(
            one(
                s,
                "SELECT 'ops.#++(int,int)'::regoperator::oid = oid, oprcode::oid \
                 FROM pg_operator WHERE oprname = '#++'"
            ),
            "t|177"
        );
    });
    let mut s = reconnect(&dir);
    ok(&mut s, "DROP OPERATOR ops.#++ (int, int)");
    assert_eq!(refused(&mut s, "SELECT 3 OPERATOR(ops.#++) 4").0, "42883");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn an_operator_is_made_used_listed_and_dropped() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE FUNCTION int_eq3(int, int) RETURNS bool LANGUAGE sql IMMUTABLE \
         AS $$ SELECT $1 = $2 $$",
        "CREATE OPERATOR === (LEFTARG = int, RIGHTARG = int, FUNCTION = int_eq3, COMMUTATOR = ===)",
        "CREATE FUNCTION f10(int, int) RETURNS int LANGUAGE sql AS $$ SELECT $1 * 10 + $2 $$",
        "CREATE OPERATOR ### (LEFTARG = int, RIGHTARG = int, FUNCTION = f10)",
        "CREATE FUNCTION neg(int) RETURNS int LANGUAGE sql AS $$ SELECT -$1 $$",
        "CREATE OPERATOR ~~~ (RIGHTARG = int, PROCEDURE = neg)",
        "CREATE TABLE t (a int)",
        "INSERT INTO t VALUES (1), (2), (3)",
    ] {
        ok(&mut s, sql);
    }
    let r = refused(
        &mut s,
        "CREATE OPERATOR === (LEFTARG = int, RIGHTARG = int, FUNCTION = int_eq3)",
    );
    assert_eq!(
        (r.0.as_str(), r.1.as_str()),
        ("42723", "operator === already exists")
    );
    let r = refused(
        &mut s,
        "CREATE OPERATOR @@@ (LEFTARG = int, RIGHTARG = int)",
    );
    assert_eq!(
        (r.0.as_str(), r.1.as_str()),
        ("42P13", "operator function must be specified")
    );
    let r = refused(
        &mut s,
        "CREATE OPERATOR @@@ (LEFTARG = int, RIGHTARG = int, FUNCTION = nosuch)",
    );
    assert_eq!(
        (r.0.as_str(), r.1.as_str()),
        ("42883", "function nosuch(integer, integer) does not exist")
    );
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(
            one(s, "SELECT 1 === 1, 1 === 2, NULL::int === 1"),
            "t|f|NULL"
        );
        assert_eq!(one(s, "SELECT a FROM t WHERE a === 2"), "2");
        assert_eq!(
            one(
                s,
                "SELECT 1 + 2 ### 3, 1 ### 2 = 12, 2 * 3 ### 4, 1 ### 2 ### 3, \
                 ~~~ 5 + 1, 2 * ~~~ 3, 1 ### 2 < 13"
            ),
            "33|t|64|123|-6|-6|t"
        );
        assert_eq!(
            one(s, "SELECT 1 ### NULL, NULL ### 1, ~~~ NULL, 1 ### '2'"),
            "NULL|NULL|NULL|12"
        );
        assert_eq!(
            one(
                s,
                "SELECT oid::regoperator, oprcode, oprcom::regoperator, oprkind \
                 FROM pg_operator WHERE oprname = '==='"
            ),
            "===(integer,integer)|int_eq3|===(integer,integer)|b"
        );
        assert_eq!(
            one(
                s,
                "SELECT '===(int,int)'::regoperator::oid = \
                 (SELECT oid FROM pg_operator WHERE oprname = '===')"
            ),
            "t"
        );
    });
    let mut s = reconnect(&dir);
    let (e, detail) = err_detail(&mut s, "DROP FUNCTION neg(int)");
    assert_eq!(
        e,
        "2BP01 cannot drop function neg(integer) because other objects depend on it"
    );
    assert_eq!(
        detail,
        "operator ~~~(NONE,integer) depends on function neg(integer)"
    );
    ok(&mut s, "DROP OPERATOR ===(int, int)");
    let r = refused(&mut s, "SELECT 1 === 1");
    assert_eq!(
        (r.0.as_str(), r.1.as_str()),
        ("42883", "operator does not exist: integer === integer")
    );
    let (e, _) = err_detail(&mut s, "DROP OPERATOR ===(int, int)");
    assert_eq!(e, "42883 operator does not exist: integer === integer");
    assert_eq!(
        notices(&mut s, "DROP OPERATOR IF EXISTS ===(int, int)"),
        [(
            String::from("operator === does not exist, skipping"),
            String::new()
        )]
    );
    ok(&mut s, "DROP OPERATOR ~~~(none, int)");
    let r = refused(&mut s, "DROP OPERATOR IF EXISTS + (int, int)");
    assert_eq!(
        (r.0.as_str(), r.1.as_str()),
        (
            "2BP01",
            "cannot drop operator +(integer,integer) because it is required by the database system"
        )
    );
    let r = refused(&mut s, "SELECT ~~~ 1");
    assert_eq!(
        (r.0.as_str(), r.1.as_str()),
        ("42883", "operator does not exist: ~~~ integer")
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// PostgreSQL reads the longest run of operator characters as one
/// operator, a trailing `-` or `+` aside unless the run holds one of
/// `~ ! @ # % ^ & | ?`.
#[test]
fn a_run_of_operator_characters_is_one_operator() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    assert_eq!(
        one(
            &mut s,
            "SELECT 1 =- 1, 1 <> -1, 2 >= -1, 1 * -1, 5 <-1, 'x' ||'y'"
        ),
        "f|t|t|-1|f|xy"
    );
    for (sql, message) in [
        (
            "SELECT 'a'||-1",
            "operator does not exist: unknown ||- integer",
        ),
        (
            "SELECT 1 !=-1",
            "operator does not exist: integer !=- integer",
        ),
    ] {
        let r = refused(&mut s, sql);
        assert_eq!((r.0.as_str(), r.1.as_str()), ("42883", message), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

/// An operator in another schema is reached by `OPERATOR(schema.op)`, and
/// a type it takes keeps it from being dropped.
#[test]
fn an_operator_is_reached_by_its_schema_and_holds_its_types() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s2",
        "CREATE FUNCTION s2.f(int, int) RETURNS int LANGUAGE sql AS $$ SELECT $1 * 10 + $2 $$",
        "CREATE OPERATOR s2.### (LEFTARG = int, RIGHTARG = int, FUNCTION = s2.f)",
        "CREATE TYPE mood AS ENUM ('a')",
        "CREATE FUNCTION mm(mood, mood) RETURNS bool LANGUAGE sql AS $$ SELECT true $$",
        "CREATE OPERATOR <<>> (LEFTARG = mood, RIGHTARG = mood, FUNCTION = mm)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT 1 OPERATOR(s2.###) 2"), "12");
    let r = refused(&mut s, "SELECT 1 ### 2");
    assert_eq!(r.0, "42883");
    // off the path, the operator is named with its schema
    let (e, detail) = err_detail(&mut s, "DROP FUNCTION s2.f(int, int)");
    assert_eq!(
        e,
        "2BP01 cannot drop function s2.f(integer,integer) because other objects depend on it"
    );
    assert_eq!(
        detail,
        "operator s2.###(integer,integer) depends on function s2.f(integer,integer)"
    );
    // two of one name, told apart by their operands
    for sql in [
        "CREATE FUNCTION f10(int, int) RETURNS int LANGUAGE sql AS $$ SELECT $1 * 10 + $2 $$",
        "CREATE OPERATOR ### (LEFTARG = int, RIGHTARG = int, FUNCTION = f10)",
        "CREATE FUNCTION tcat(text, text) RETURNS text LANGUAGE sql AS $$ SELECT $1 || '+' || $2 $$",
        "CREATE OPERATOR ### (LEFTARG = text, RIGHTARG = text, FUNCTION = tcat)",
        "CREATE FUNCTION itcat(int, text) RETURNS text LANGUAGE sql AS $$ SELECT $1 || '~' || $2 $$",
        "CREATE OPERATOR ### (LEFTARG = int, RIGHTARG = text, FUNCTION = itcat)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT 'a'::text ### 'b'::text, 1 ### 2, 1 ### 2 || 'x', 2 ### 3 * 4, \
             1 ### 'x'::text"
        ),
        "a+b|12|12x|32|1~x"
    );
    assert_eq!(
        ok(
            &mut s,
            "SELECT oid::regoperator FROM pg_operator WHERE oprname = '###' \
             ORDER BY oid"
        ),
        [
            "s2.###(integer,integer)",
            "###(integer,integer)",
            "###(text,text)",
            "###(integer,text)"
        ]
    );
    let r = refused(
        &mut s,
        "CREATE OPERATOR nosuch.=== (LEFTARG = int, RIGHTARG = int, FUNCTION = mm)",
    );
    assert_eq!(
        (r.0.as_str(), r.1.as_str()),
        ("3F000", "schema \"nosuch\" does not exist")
    );
    let (e, detail) = err_detail(&mut s, "DROP TYPE mood");
    assert_eq!(
        e,
        "2BP01 cannot drop type mood because other objects depend on it"
    );
    assert_eq!(
        detail,
        "function mm(mood,mood) depends on type mood\noperator <<>>(mood,mood) depends on type mood"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
