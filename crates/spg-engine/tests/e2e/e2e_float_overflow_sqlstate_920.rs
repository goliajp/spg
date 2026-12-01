//! 9.2.0 — a float8 past its range is 22003, as PostgreSQL 18.6 answers
//! it (`ERROR: 22003: value out of range: overflow`, and `underflow`). SPG
//! answered 42883, the code for a function that does not exist, so a
//! client branching on the class read a range error as a missing function.

use spg_engine::Engine;

#[test]
fn a_float_past_its_range_is_22003() {
    let mut e = Engine::new();
    for (sql, msg) in [
        ("SELECT 1e308::float8 * 10", "value out of range: overflow"),
        (
            "SELECT 1e-308::float8 * 1e-308",
            "value out of range: underflow",
        ),
    ] {
        let err = e.execute(sql).expect_err(sql);
        let (code, said) = spg_engine::sqlstate::error_to_wire(&err);
        assert_eq!((code.as_ref(), said.as_str()), ("22003", msg), "{sql}");
    }
}
