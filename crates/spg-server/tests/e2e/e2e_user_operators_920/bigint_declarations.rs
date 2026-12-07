use std::net::TcpStream;

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn builtin_bigint_arithmetic_operators_keep_signature_and_errors() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = crate::common::ChildGuard(child);
    for (symbol, function, routine_oid, left, right, value) in [
        ("#+", "int8pl", 463, 2147483648_i64, 5, 2147483653_i64),
        ("##", "pg_catalog.int8mi", 464, 12, 5, 7),
        ("#*", "int8mul", 465, 2147483648, 5, 10737418240),
        ("#/", "pg_catalog.int8div", 466, -12, 5, -2),
    ] {
        ok(
            &mut s,
            &format!(
                "CREATE OPERATOR {symbol} (LEFTARG = bigint, RIGHTARG = bigint, FUNCTION = {function})"
            ),
        );
        let sql = format!(
            "SELECT ({left})::bigint {symbol} {right}::bigint, NULL::bigint {symbol} 0::bigint"
        );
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
    assert_bigint_operator_errors(&mut s);
}

fn assert_bigint_operator_errors(s: &mut TcpStream) {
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
        assert_eq!(refused(s, sql).0, state, "{sql}");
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
