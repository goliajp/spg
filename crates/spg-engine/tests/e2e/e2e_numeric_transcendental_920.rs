//! NUMERIC ln, log, exp and `^` carry the digits PostgreSQL 18.6 gives
//! them: at least 16 significant digits of the result, however large or
//! small it is, never fewer fractional digits than an argument has, and at
//! most 1000. SPG worked at a fixed 28–32 digits, so a tiny argument read
//! as zero (`log(1e-40)` never returned) and a small result lost its
//! digits. A numeric with more than 38 fractional digits also failed every
//! comparison and remainder. Every expected value is from live PG.

use spg_engine::{Engine, QueryResult};

fn one(e: &mut Engine, sql: &str) -> String {
    match e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"))
    {
        QueryResult::Rows { rows, .. } => match &rows[0].values[0] {
            spg_storage::Value::Text(s) => s.to_string(),
            other => panic!("{sql}: expected Text, got {other:?}"),
        },
        other => panic!("{sql}: expected Rows, got {other:?}"),
    }
}

fn refused(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Err(err) => format!("{err:?}"),
        Ok(r) => panic!("{sql}: expected an error, got {r:?}"),
    }
}

#[test]
fn the_result_keeps_sixteen_significant_digits() {
    let mut e = Engine::new();
    for (expr, want) in [
        ("ln(1e-20::numeric)", "-46.05170185988091368036"),
        ("ln(1.0000001::numeric)", "0.00000009999999500000033"),
        ("ln(1.05::numeric)", "0.048790164169432003"),
        ("ln(1::numeric)", "0.0000000000000000"),
        (
            "log(1e-40::numeric)",
            "-40.0000000000000000000000000000000000000000",
        ),
        (
            "log(2::numeric, 1e-30::numeric)",
            "-99.657842846620870436109582884682",
        ),
        ("log(1.0000001::numeric)", "0.00000004342944601885292"),
        (
            "exp(-50::numeric)",
            "0.0000000000000000000001928749847963918",
        ),
        (
            "exp(100::numeric)",
            "26881171418161354484126255515800135873611119",
        ),
        (
            "exp(1.000000000000000000000000::numeric)",
            "2.718281828459045235360287",
        ),
        (
            "power(10::numeric, -20::numeric)",
            "0.000000000000000000010000000000000000",
        ),
        (
            "power(1.0001::numeric, 10000::numeric)",
            "2.7181459268252249",
        ),
        ("1.1::numeric ^ 100.5::numeric", "14453.228155208372"),
        ("(-2)::numeric ^ -3", "-0.1250000000000000"),
        ("2::numeric ^ 100", "1267650600228229401496703205376"),
        ("0::numeric ^ 0.5", "0.0000000000000000"),
        (
            "3::numeric ^ 1.0000000000000000000001",
            "3.0000000000000000000003",
        ),
        // log of two arguments has only the numeric overload
        ("log('2', '64')", "6.0000000000000000"),
        ("pg_typeof(log('2', '64'))", "numeric"),
        ("log(3::smallint, '8')", "1.8927892607143723"),
        ("pg_typeof(log('100'))", "double precision"),
    ] {
        assert_eq!(
            one(&mut e, &format!("SELECT ({expr})::text")),
            want,
            "{expr}"
        );
    }
}

#[test]
fn the_digits_stop_at_a_thousand() {
    let mut e = Engine::new();
    for (expr, want) in [
        ("length(exp(-6000::numeric)::text)", "1002"),
        ("(exp(-6000::numeric) = 0)::text", "true"),
        ("length((0.5::numeric ^ 3000)::text)", "921"),
        ("right((0.5::numeric ^ 3000)::text, 16)", "8128548625557735"),
        ("length(log(7::numeric, 7e-300::numeric)::text)", "305"),
        ("length((2::numeric ^ 100000)::text)", "30103"),
    ] {
        assert_eq!(
            one(&mut e, &format!("SELECT ({expr})::text")),
            want,
            "{expr}"
        );
    }
    for sql in [
        "SELECT exp(6000::numeric)",
        "SELECT 10::numeric ^ 200000",
        "SELECT 10::numeric ^ 7000.5",
    ] {
        let err = refused(&mut e, sql);
        assert!(
            err.contains("value overflows numeric format"),
            "{sql}: {err}"
        );
    }
    let err = refused(&mut e, "SELECT 0::numeric ^ -1");
    assert!(
        err.contains("zero raised to a negative power is undefined"),
        "{err}"
    );
    let err = refused(&mut e, "SELECT (-2)::numeric ^ 0.5");
    assert!(
        err.contains("non-integer power yields a complex result"),
        "{err}"
    );
}

#[test]
fn many_fractional_digits_still_compare() {
    let mut e = Engine::new();
    for (expr, want) in [
        ("(1e-50::numeric = 0)::text", "false"),
        ("(1e-50::numeric > 0)::text", "true"),
        ("(1e-60::numeric < 1e-59::numeric)::text", "true"),
        (
            "(1e-50::numeric % 3e-51::numeric)::text",
            "0.000000000000000000000000000000000000000000000000001",
        ),
        (
            "(12.5::numeric % 1e-45::numeric)::text",
            "0.000000000000000000000000000000000000000000000",
        ),
        (
            "(123456789012345678901234567890123456789012.5::numeric % 7.25)::text",
            "2.50",
        ),
        (
            "(SELECT string_agg(x::text, ',' ORDER BY x) FROM (VALUES (1e-50::numeric), (2.5::numeric), (-1e-45::numeric)) v(x))",
            "-0.000000000000000000000000000000000000000000001,0.00000000000000000000000000000000000000000000000001,2.5",
        ),
        (
            "least(1e-50::numeric, 7::numeric)::text",
            "0.00000000000000000000000000000000000000000000000001",
        ),
        ("(1e-50::numeric BETWEEN 0 AND 1)::text", "true"),
        (
            "(SELECT count(DISTINCT x) FROM (VALUES (1e-50::numeric), (1.00e-50::numeric), (3::numeric)) v(x))::text",
            "2",
        ),
    ] {
        assert_eq!(one(&mut e, &format!("SELECT {expr}")), want, "{expr}");
    }
}

#[test]
fn a_filter_against_an_integer_column_compares_exactly() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE ti (i int, n numeric)").unwrap();
    e.execute("INSERT INTO ti VALUES (1, 1e-50), (0, 1e-50), (-1, -1e-50)")
        .unwrap();
    assert_eq!(
        one(
            &mut e,
            "SELECT string_agg(i::text, ',' ORDER BY i) FROM ti WHERE n < i"
        ),
        "1"
    );
    assert_eq!(
        one(
            &mut e,
            "SELECT string_agg(i::text, ',' ORDER BY i) FROM ti WHERE n > i"
        ),
        "-1,0"
    );
}
