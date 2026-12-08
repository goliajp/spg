use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_range_arrays_920::described_oids;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn builtin_integer_ordering_operators_keep_boolean_signatures_after_reopen() {
    let dir = unique_dir();
    let (child, mut stream) = start(&dir);
    let functions = [
        ("<#", "int4lt", 66, "-2147483648", "2147483647"),
        (">#", "pg_catalog.int4gt", 147, "-7", "-8"),
        ("<=#", "int4le", 149, "8", "8"),
        (">=#", "pg_catalog.int4ge", 150, "8", "8"),
    ];
    for (symbol, function, ..) in functions {
        ok(
            &mut stream,
            &format!(
                "CREATE OPERATOR {symbol} (FUNCTION = {function}, LEFTARG = int, RIGHTARG = int)"
            ),
        );
    }
    let _child = crate::common::ChildGuard(across_restarts(&dir, child, |stream| {
        for (symbol, _, oid, left, right) in functions {
            let sql = format!(
                "SELECT ({left})::int OPERATOR(public.{symbol}) ({right})::int,                  NULL::int OPERATOR(public.{symbol}) 0"
            );
            assert_eq!(described_oids(stream, &sql), [16, 16]);
            assert_eq!(one(stream, &sql), "t|NULL", "{sql}");
            let sql = format!(
                "SELECT oprleft, oprright, oprresult, oprcode::oid FROM pg_operator                  WHERE oprname = '{symbol}' AND oprleft = 23 AND oprright = 23"
            );
            assert_eq!(one(stream, &sql), format!("23|23|16|{oid}"));
        }
    }));
}

#[test]
fn builtin_integer_inequality_operator_matches_direct_calls() {
    let dir = unique_dir();
    let (child, mut stream) = start(&dir);
    let _child = crate::common::ChildGuard(child);
    ok(
        &mut stream,
        "CREATE OPERATOR <># (FUNCTION = pg_catalog.int4ne, LEFTARG = int, RIGHTARG = int)",
    );
    let sql = "SELECT 8 <># 8, 9 <># 8, 8 <># NULL::int, int4ne(8, 8), pg_catalog.int4ne(9, 8)";
    assert_eq!(described_oids(&mut stream, sql), [16; 5]);
    assert_eq!(one(&mut stream, sql), "f|t|NULL|f|t");
    assert_eq!(
        one(
            &mut stream,
            "SELECT oprleft, oprright, oprresult, oprcode::oid FROM pg_operator WHERE oprname = '<>#'",
        ),
        "23|23|16|144",
    );
    let incompatible =
        "CREATE OPERATOR <>% (FUNCTION = pg_catalog.int4ne, LEFTARG = int, RIGHTARG = bigint)";
    assert_eq!(refused(&mut stream, incompatible).0, "42883");
}

#[test]
fn builtin_bigint_ordering_operators_keep_boolean_signatures_after_reopen() {
    let dir = unique_dir();
    let (child, mut stream) = start(&dir);
    let functions = [
        ("<#", "int8lt", 469),
        (">#", "pg_catalog.int8gt", 470),
        ("<=#", "int8le", 471),
        (">=#", "pg_catalog.int8ge", 472),
    ];
    for (symbol, function, _) in functions {
        ok(
            &mut stream,
            &format!(
                "CREATE OPERATOR {symbol} (FUNCTION = {function}, LEFTARG = bigint, RIGHTARG = bigint)"
            ),
        );
    }
    let _child = crate::common::ChildGuard(across_restarts(&dir, child, |stream| {
        for ((symbol, _, oid), expected) in functions
            .into_iter()
            .zip(["t|f|NULL", "f|f|NULL", "t|t|NULL", "f|t|NULL"])
        {
            let low = "'-9223372036854775808'::bigint";
            let high = "'9223372036854775807'::bigint";
            let op = format!("OPERATOR(public.{symbol})");
            let sql =
                format!("SELECT {low} {op} {high}, {high} {op} {high}, NULL::bigint {op} {high}");
            assert_eq!(described_oids(stream, &sql), [16; 3]);
            assert_eq!(one(stream, &sql), expected, "{sql}");
            let sql = format!(
                "SELECT oprleft, oprright, oprresult, oprcode::oid FROM pg_operator
                 WHERE oprname = '{symbol}' AND oprleft = 20 AND oprright = 20"
            );
            assert_eq!(one(stream, &sql), format!("20|20|16|{oid}"));
        }
    }));
}

#[test]
fn builtin_bigint_inequality_operator_matches_direct_calls() {
    let dir = unique_dir();
    let (child, mut stream) = start(&dir);
    let _child = crate::common::ChildGuard(child);
    let incompatible =
        "CREATE OPERATOR <>% (FUNCTION = pg_catalog.int8ne, LEFTARG = bigint, RIGHTARG = int)";
    assert_eq!(refused(&mut stream, incompatible).0, "42883");
    ok(
        &mut stream,
        "CREATE OPERATOR <># (FUNCTION = pg_catalog.int8ne, LEFTARG = bigint, RIGHTARG = bigint)",
    );
    let sql = "SELECT 4294967297::bigint <># 1::bigint, 1::bigint <># 1::bigint,
                      1::bigint <># NULL::bigint, pg_catalog.int8ne(4294967297::bigint, 1::bigint)";
    assert_eq!(described_oids(&mut stream, sql), [16; 4]);
    assert_eq!(one(&mut stream, sql), "t|f|NULL|t");
    assert_eq!(
        one(
            &mut stream,
            "SELECT oprleft, oprright, oprresult, oprcode::oid FROM pg_operator WHERE oprname = '<>#'",
        ),
        "20|20|16|468",
    );
}
