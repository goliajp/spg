//! The notices the public `parse_*_noting` functions return are plain message text, as they
//! were before 9.2.0's `ALTER COLUMN … TYPE` precision warning: that warning is placed and
//! sent by the engine, and none of these functions returns it.

use spg_sql::lexer::Dialect;
use spg_sql::parser::{
    parse_noting_leaving_collations, parse_readonly_noting, parse_statement_noting,
};

#[test]
fn a_retyped_column_precision_is_not_a_public_parse_notice() {
    for sql in [
        "ALTER TABLE t ALTER COLUMN c TYPE time(7)",
        "ALTER TABLE t ALTER COLUMN c TYPE timestamp(9) with time zone, ALTER d TYPE interval(8)",
    ] {
        let (_, notices) = parse_statement_noting(sql, Dialect::PG).unwrap();
        assert_eq!(notices, Vec::<String>::new(), "{sql}");
        let (_, notices) = parse_readonly_noting(sql, Dialect::PG).unwrap();
        assert_eq!(notices, Vec::<String>::new(), "{sql}");
        for logged in [false, true] {
            let (_, notices) =
                parse_noting_leaving_collations(sql, Dialect::PG, (false, logged), &[]).unwrap();
            assert_eq!(notices, Vec::<String>::new(), "{sql}");
        }
    }
    // a cast's warning is still the parser's, as plain text
    let (_, notices) = parse_statement_noting("SELECT '1'::time(7)", Dialect::PG).unwrap();
    assert_eq!(notices, ["TIME(7) precision reduced to maximum allowed, 6"]);
}
