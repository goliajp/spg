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

#[test]
fn builtin_arithmetic_operators_keep_signature_and_errors() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = crate::common::ChildGuard(child);
    for (symbol, function, routine_oid, value) in [
        ("##", "pg_catalog.int4mi", 181, "7"),
        ("#*", "int4mul", 141, "60"),
        ("#/", "pg_catalog.int4div", 154, "2"),
    ] {
        ok(
            &mut s,
            &format!(
                "CREATE OPERATOR {symbol} (LEFTARG = int, RIGHTARG = int, FUNCTION = {function})"
            ),
        );
        let sql = format!("SELECT 12 {symbol} 5, 12 {symbol} NULL");
        assert_eq!(
            crate::e2e_range_arrays_920::described_oids(&mut s, &sql),
            [23, 23]
        );
        assert_eq!(one(&mut s, &sql), format!("{value}|NULL"));
        assert_eq!(
            one(
                &mut s,
                &format!(
                    "SELECT oprleft, oprright, oprresult, oprcode::oid FROM pg_operator \
                         WHERE oprname = '{symbol}' AND oprleft = 23 AND oprright = 23"
                ),
            ),
            format!("23|23|23|{routine_oid}"),
        );
    }
    assert_eq!(refused(&mut s, "SELECT 12 #/ 0").0, "22012");
    assert_eq!(refused(&mut s, "SELECT 2147483647 #* 2").0, "22003");
    assert_eq!(
        refused(
            &mut s,
            "CREATE OPERATOR #+ (LEFTARG = bigint, RIGHTARG = int, FUNCTION = pg_catalog.int4mi)",
        )
        .0,
        "42883",
    );
}

#[test]
fn builtin_equality_operator_describes_boolean_after_reopen() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    ok(&mut s, "CREATE SCHEMA ops");
    ok(
        &mut s,
        "CREATE OPERATOR ops.#= (LEFTARG = int, RIGHTARG = int, FUNCTION = pg_catalog.int4eq)",
    );
    ok(
        &mut s,
        "CREATE VIEW result AS SELECT 5 OPERATOR(ops.#=) 5 AS same",
    );
    let child = across_restarts(&dir, child, |s| {
        let sql = "SELECT 12 OPERATOR(ops.#=) 5, 5 OPERATOR(ops.#=) NULL, same FROM result";
        assert_eq!(
            crate::e2e_range_arrays_920::described_oids(s, sql),
            [16, 16, 16]
        );
        assert_eq!(one(s, sql), "f|NULL|t");
        assert_eq!(
            one(
                s,
                "SELECT oprleft, oprright, oprresult, oprcode::oid FROM pg_operator WHERE oprname = '#='",
            ),
            "23|23|16|65",
        );
    });
    let _child = crate::common::ChildGuard(child);
}

#[test]
fn builtin_bigint_arithmetic_operators_keep_signature_and_errors() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = crate::common::ChildGuard(child);
    for (symbol, function, routine_oid, expression, value) in [
        (
            "#+",
            "int8pl",
            463,
            "2147483648::bigint #+ 5::bigint",
            "2147483653",
        ),
        (
            "##",
            "pg_catalog.int8mi",
            464,
            "12::bigint ## 5::bigint",
            "7",
        ),
        (
            "#*",
            "int8mul",
            465,
            "2147483648::bigint #* 5::bigint",
            "10737418240",
        ),
        (
            "#/",
            "pg_catalog.int8div",
            466,
            "(-12)::bigint #/ 5::bigint",
            "-2",
        ),
    ] {
        ok(
            &mut s,
            &format!(
                "CREATE OPERATOR {symbol} (LEFTARG = bigint, RIGHTARG = bigint, FUNCTION = {function})"
            ),
        );
        let sql = format!("SELECT {expression}, NULL::bigint {symbol} 0::bigint");
        assert_eq!(
            crate::e2e_range_arrays_920::described_oids(&mut s, &sql),
            [20, 20]
        );
        assert_eq!(one(&mut s, &sql), format!("{value}|NULL"));
        let sql = format!(
            "SELECT oprleft, oprright, oprresult, oprcode::oid FROM pg_operator              WHERE oprname = '{symbol}' AND oprleft = 20 AND oprright = 20"
        );
        assert_eq!(one(&mut s, &sql), format!("20|20|20|{routine_oid}"));
    }
    for (sql, state) in [
        ("SELECT 12::bigint #/ 0::bigint", "22012"),
        ("SELECT '9223372036854775807'::bigint #+ 1::bigint", "22003"),
        (
            "SELECT ((-9223372036854775807)::bigint - 1::bigint) ## 1::bigint",
            "22003",
        ),
        ("SELECT '9223372036854775807'::bigint #* 2::bigint", "22003"),
        (
            "SELECT ((-9223372036854775807)::bigint - 1::bigint) #/ (-1)::bigint",
            "22003",
        ),
        (
            "CREATE OPERATOR %%% (LEFTARG = bigint, RIGHTARG = int, FUNCTION = pg_catalog.int8mi)",
            "42883",
        ),
    ] {
        assert_eq!(refused(&mut s, sql).0, state, "{sql}");
    }
}

#[test]
fn builtin_bigint_equality_operator_keeps_boolean_result_after_reopen() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    ok(&mut s, "CREATE SCHEMA ops");
    ok(
        &mut s,
        "CREATE OPERATOR ops.#= (LEFTARG = bigint, RIGHTARG = bigint, FUNCTION = pg_catalog.int8eq)",
    );
    ok(
        &mut s,
        "CREATE VIEW result AS SELECT 5::bigint OPERATOR(ops.#=) 5::bigint AS same",
    );
    let child = across_restarts(&dir, child, |s| {
        let sql = "SELECT 12::bigint OPERATOR(ops.#=) 5::bigint,                    5::bigint OPERATOR(ops.#=) NULL::bigint, same FROM result";
        assert_eq!(
            crate::e2e_range_arrays_920::described_oids(s, sql),
            [16, 16, 16]
        );
        assert_eq!(one(s, sql), "f|NULL|t");
        assert_eq!(
            one(
                s,
                "SELECT oprleft, oprright, oprresult, oprcode::oid FROM pg_operator WHERE oprname = '#='",
            ),
            "20|20|16|467",
        );
    });
    let _child = crate::common::ChildGuard(child);
}

#[test]
fn bigint_operator_resolves_builtin_and_qualified_user_function() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = crate::common::ChildGuard(child);
    ok(
        &mut s,
        "CREATE FUNCTION public.int8pl(bigint,bigint) RETURNS bigint LANGUAGE sql          IMMUTABLE AS $$ SELECT 42::bigint $$",
    );
    ok(
        &mut s,
        "CREATE OPERATOR #@ (LEFTARG = bigint, RIGHTARG = bigint, FUNCTION = public.int8pl)",
    );
    ok(
        &mut s,
        "CREATE OPERATOR #+ (LEFTARG = bigint, RIGHTARG = bigint, FUNCTION = int8pl)",
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT 5::bigint #+ 6::bigint, 5::bigint #@ 6::bigint"
        ),
        "11|42"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT a.oprcode::oid, b.oprcode::oid = 'public.int8pl(bigint,bigint)'::regprocedure::oid              FROM pg_operator a, pg_operator b WHERE a.oprname = '#+' AND b.oprname = '#@'",
        ),
        "463|t"
    );
}
