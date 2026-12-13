use std::net::TcpStream;

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_range_arrays_920::described_oids;
use crate::e2e_table_locks_920::{ok, unique_dir};

struct MixedIntegerOperator {
    symbol: &'static str,
    function: &'static str,
    oids: [i32; 2],
    answers: [&'static str; 2],
}

const ORDERS: [(&str, &str, &str, &str); 2] = [
    ("int", "bigint", "(-7)::int", "4294967297::bigint"),
    ("bigint", "int", "4294967297::bigint", "(-7)::int"),
];

fn declare(stream: &mut TcpStream, operators: &[MixedIntegerOperator]) {
    for op in operators {
        for ((left, right, ..), prefix) in ORDERS.into_iter().zip(["pg_catalog.int48", "int84"]) {
            ok(
                stream,
                &format!(
                    "CREATE OPERATOR {} (FUNCTION = {prefix}{}, LEFTARG = {left}, RIGHTARG = {right})",
                    op.symbol, op.function,
                ),
            );
        }
    }
}

fn check_operators(stream: &mut TcpStream, operators: &[MixedIntegerOperator], result_oid: u32) {
    for op in operators {
        let spelling = format!("OPERATOR(public.{})", op.symbol);
        for (at, (lt, _, left, right)) in ORDERS.into_iter().enumerate() {
            let sql = format!("SELECT {left} {spelling} {right}, NULL::{lt} {spelling} {right}");
            assert_eq!(described_oids(stream, &sql), [result_oid; 2]);
            assert_eq!(
                one(stream, &sql),
                format!("{}|NULL", op.answers[at]),
                "{sql}"
            );
            let (left_oid, right_oid) = [(23, 20), (20, 23)][at];
            let row = one(
                stream,
                &format!(
                    "SELECT oprleft, oprright, oprresult, oprcode::oid FROM pg_operator
                     WHERE oprname = '{}' AND oprleft = {left_oid} AND oprright = {right_oid}",
                    op.symbol,
                ),
            );
            assert_eq!(
                row,
                format!("{left_oid}|{right_oid}|{result_oid}|{}", op.oids[at])
            );
        }
    }
}
#[test]
fn mixed_integer_arithmetic_operators_use_bigint_after_reopen() {
    let operators = [
        MixedIntegerOperator {
            symbol: "+#",
            function: "pl",
            oids: [1278, 1274],
            answers: ["4294967290", "4294967290"],
        },
        MixedIntegerOperator {
            symbol: "-#",
            function: "mi",
            oids: [1279, 1275],
            answers: ["-4294967304", "4294967304"],
        },
        MixedIntegerOperator {
            symbol: "*#",
            function: "mul",
            oids: [1280, 1276],
            answers: ["-30064771079", "-30064771079"],
        },
        MixedIntegerOperator {
            symbol: "/#",
            function: "div",
            oids: [1281, 1277],
            answers: ["0", "-613566756"],
        },
    ];
    let dir = unique_dir();
    let (child, mut stream) = start(&dir);
    declare(&mut stream, &operators);
    let bad_signature =
        "CREATE OPERATOR !# (FUNCTION = pg_catalog.int48pl, LEFTARG = bigint, RIGHTARG = int)";
    assert_eq!(refused(&mut stream, bad_signature).0, "42883");
    let _child = crate::common::ChildGuard(across_restarts(&dir, child, |stream| {
        check_operators(stream, &operators, 20);
        assert_eq!(refused(stream, "SELECT 1::int /# 0::bigint").0, "22012");
        assert_eq!(
            refused(stream, "SELECT '9223372036854775807'::bigint +# 1::int").0,
            "22003",
        );
    }));
}
#[test]
fn mixed_integer_comparison_operators_use_boolean_after_reopen() {
    let operators = [
        MixedIntegerOperator {
            symbol: "=#",
            function: "eq",
            oids: [852, 474],
            answers: ["f", "f"],
        },
        MixedIntegerOperator {
            symbol: "<>#",
            function: "ne",
            oids: [853, 475],
            answers: ["t", "t"],
        },
        MixedIntegerOperator {
            symbol: "<#",
            function: "lt",
            oids: [854, 476],
            answers: ["t", "f"],
        },
        MixedIntegerOperator {
            symbol: ">#",
            function: "gt",
            oids: [855, 477],
            answers: ["f", "t"],
        },
        MixedIntegerOperator {
            symbol: "<=#",
            function: "le",
            oids: [856, 478],
            answers: ["t", "f"],
        },
        MixedIntegerOperator {
            symbol: ">=#",
            function: "ge",
            oids: [857, 479],
            answers: ["f", "t"],
        },
    ];
    let dir = unique_dir();
    let (child, mut stream) = start(&dir);
    declare(&mut stream, &operators);
    let bad_signature =
        "CREATE OPERATOR !# (FUNCTION = pg_catalog.int84eq, LEFTARG = int, RIGHTARG = bigint)";
    assert_eq!(refused(&mut stream, bad_signature).0, "42883");
    let _child = crate::common::ChildGuard(across_restarts(&dir, child, |stream| {
        check_operators(stream, &operators, 16);
        assert_eq!(
            one(stream, "SELECT 7::int =# 7::bigint, 7::bigint =# 7::int"),
            "t|t"
        );
    }));
}
#[test]
fn mixed_integer_operator_declarations_do_not_create_objects_on_legacy_replay() {
    let dir = unique_dir();
    // this 9.1.0 WAL contains two no-op CREATE OPERATOR records and three persisted rows
    let wal = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../xtests/upgrade-fixtures/replay-resolution/910-wal-mixed-operators/d.wal"
    ));
    std::fs::write(dir.join("d.wal"), wal).unwrap();
    let (child, mut stream) = start(&dir);
    let _child = crate::common::ChildGuard(child);
    assert_eq!(
        one(
            &mut stream,
            "SELECT string_agg(tag || ':' || value, ',' ORDER BY tag) FROM r136_old_data",
        ),
        "body-local:,builtin-add:4294967290,builtin-less:true",
    );
    assert_eq!(
        one(
            &mut stream,
            "SELECT count(*) FROM pg_operator o JOIN pg_namespace n ON n.oid = o.oprnamespace
             WHERE n.nspname = 'public' AND o.oprname IN ('+#', '<#')",
        ),
        "0",
    );
}
