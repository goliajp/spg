use std::net::TcpStream;

use super::{assert_truncation_warnings, connect, execute, prepare, query_ok, spawn};

fn assert_row_binding(
    stream: &mut TcpStream,
    id: u32,
    binding: &[u8],
    modern: bool,
    expected: (&[Option<i64>], &[&str]),
) {
    let (rows, warnings) = execute(stream, id, binding, modern);
    assert_eq!(rows, expected.0);
    assert_eq!(usize::from(warnings), expected.1.len());
    assert_truncation_warnings(stream, modern, expected.1);
}

const NUMERIC_ONE: &[u8] = &[0, 1, 8, 0, 1, 0, 0, 0, 0, 0, 0, 0];
const TEXT_ONE: &[u8] = b"\x00\x01\xfd\x00\x011";
const REUSED_TWO_WITH_SUFFIX: &[u8] = b"\x00\x00\x022x";
const REUSED_ONE: &[u8] = b"\x00\x00\x011";
const NUMERIC_ROWS: &[Option<i64>] = &[Some(1), Some(1), None, Some(0)];
const COLUMN_WARNINGS: &[&str] = &["1abc", "abc"];

fn setup_text_rows(stream: &mut TcpStream) {
    query_ok(
        stream,
        "CREATE TABLE retyped (id INT PRIMARY KEY, v VARCHAR(10), b INT)",
    );
    query_ok(
        stream,
        "INSERT INTO retyped VALUES (1,'1abc',1),(2,'01',1),(3,NULL,1),(4,'abc',1)",
    );
}

#[test]
fn row_order_retains_number_type_when_rebound_with_text() {
    let (_guard, addr) = spawn();
    for modern in [false, true] {
        let mut stream = connect(&addr, modern);
        setup_text_rows(&mut stream);
        for (comparison, warnings) in [
            ("(v,b) >= (?,1)", ["1abc", "2x", "abc"]),
            ("(?,1) <= (v,b)", ["2x", "1abc", "abc"]),
        ] {
            let sql = format!("SELECT CAST({comparison} AS SIGNED) FROM retyped ORDER BY id");
            let id = prepare(&mut stream, &sql, modern);
            for binding in [NUMERIC_ONE, TEXT_ONE] {
                assert_row_binding(
                    &mut stream,
                    id,
                    binding,
                    modern,
                    (NUMERIC_ROWS, COLUMN_WARNINGS),
                );
            }
            let retyped_rows = &[Some(0), Some(0), None, Some(0)];
            assert_row_binding(
                &mut stream,
                id,
                REUSED_TWO_WITH_SUFFIX,
                modern,
                (retyped_rows, &warnings),
            );
            assert_row_binding(
                &mut stream,
                id,
                REUSED_TWO_WITH_SUFFIX,
                modern,
                (retyped_rows, &warnings),
            );
            assert_row_binding(
                &mut stream,
                id,
                REUSED_ONE,
                modern,
                (NUMERIC_ROWS, COLUMN_WARNINGS),
            );
        }
        query_ok(&mut stream, "DROP TABLE retyped");
    }
}

#[test]
fn row_order_retyping_is_local_to_the_prepared_statement() {
    let (_guard, addr) = spawn();
    for modern in [false, true] {
        let mut stream = connect(&addr, modern);
        setup_text_rows(&mut stream);
        let sql = "SELECT CAST((v,b) >= (?,1) AS SIGNED) FROM retyped ORDER BY id";
        let earlier = prepare(&mut stream, sql, modern);
        assert_row_binding(
            &mut stream,
            earlier,
            NUMERIC_ONE,
            modern,
            (NUMERIC_ROWS, COLUMN_WARNINGS),
        );

        let id = prepare(&mut stream, sql, modern);
        assert_row_binding(
            &mut stream,
            id,
            TEXT_ONE,
            modern,
            (&[Some(1), Some(0), None, Some(1)], &[]),
        );
        assert_row_binding(
            &mut stream,
            id,
            REUSED_ONE,
            modern,
            (&[Some(1), Some(0), None, Some(1)], &[]),
        );
        let null_rows = &[None; 4];
        assert_row_binding(&mut stream, id, &[1, 0], modern, (null_rows, &[]));
        assert_row_binding(
            &mut stream,
            id,
            NUMERIC_ONE,
            modern,
            (NUMERIC_ROWS, COLUMN_WARNINGS),
        );
        assert_row_binding(
            &mut stream,
            id,
            TEXT_ONE,
            modern,
            (NUMERIC_ROWS, COLUMN_WARNINGS),
        );
        assert_row_binding(
            &mut stream,
            id,
            &[1, 0],
            modern,
            (null_rows, COLUMN_WARNINGS),
        );
        query_ok(&mut stream, "DROP TABLE retyped");
    }
}

#[test]
fn row_order_warns_only_when_a_retyped_operand_is_read() {
    let (_guard, addr) = spawn();
    for modern in [false, true] {
        let mut stream = connect(&addr, modern);
        setup_text_rows(&mut stream);
        for (expr, filter, expected) in [
            ("(v,b) >= (?,1)", "id=3", (&[None][..], &[][..])),
            ("(?,1) <= (v,b)", "id=3", (&[None], &["2x"])),
            ("(v,b) >= (?,1)", "id=0", (&[], &[])),
            ("(id,v) >= (0,?)", "id > 0", (&[Some(1); 4], &[])),
        ] {
            let sql =
                format!("SELECT CAST({expr} AS SIGNED) FROM retyped WHERE {filter} ORDER BY id");
            let id = prepare(&mut stream, &sql, modern);
            assert_row_binding(&mut stream, id, NUMERIC_ONE, modern, (expected.0, &[]));
            assert_row_binding(&mut stream, id, b"\x00\x01\xfd\x00\x022x", modern, expected);
        }
        query_ok(&mut stream, "DROP TABLE retyped");
    }
}
