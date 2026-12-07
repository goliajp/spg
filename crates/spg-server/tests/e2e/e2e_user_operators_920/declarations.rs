use crate::e2e_drop_column_920::{across_restarts, one, reconnect, start};
use crate::e2e_error_position_900::{refused, refused_at_parse};
use crate::e2e_table_locks_920::{ok, unique_dir};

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
fn overlong_operator_errors_point_to_the_symbol_in_queries_and_ddl() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = crate::common::ChildGuard(child);
    let operator = "#".repeat(64);
    let message = format!("operator too long at or near \"{operator}\"");
    for (prefix, suffix) in [
        ("SELECT 1 ", " 2"),
        ("SELECT ", " 2"),
        ("SELECT 'é', 1 OPERATOR(public.", ") 2"),
        ("DROP OPERATOR IF EXISTS public.", " (integer, integer)"),
        (
            "ALTER OPERATOR public.",
            " (integer, integer) SET SCHEMA public",
        ),
    ] {
        let sql = format!("{prefix}{operator}{suffix}");
        let position = (prefix.chars().count() + 1).to_string();
        assert_eq!(
            refused(&mut s, &sql),
            ("42601".to_owned(), message.clone(), Some(position.clone())),
            "{sql}"
        );
        assert_eq!(
            refused_at_parse(&mut s, &sql),
            ("42601".to_owned(), Some(position)),
            "{sql}"
        );
    }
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
