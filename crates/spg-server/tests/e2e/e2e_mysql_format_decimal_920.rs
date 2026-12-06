use crate::e2e_mysqlwire_query::{auth_open_mode, exec_ok, query_rows, spawn};

#[test]
fn format_rounds_exact_values_before_grouping_digits() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "CREATE TABLE prices (price DECIMAL(38, 3))");
    exec_ok(
        &mut s,
        "INSERT INTO prices VALUES (1.005), (-1.005), (999.995), (1234567890123456789012345678.555)",
    );
    assert_eq!(
        query_rows(&mut s, "SELECT FORMAT(price, 2) FROM prices ORDER BY price"),
        [
            "-1.01",
            "1.01",
            "1,000.00",
            "1,234,567,890,123,456,789,012,345,678.56"
        ]
        .map(|value| vec![Some(value.into())]),
    );
}

#[test]
fn format_preserves_exact_literals_and_large_integers() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    assert_eq!(
        query_rows(
            &mut s,
            "SELECT FORMAT(1.005, 2), FORMAT(0.125, 2), FORMAT(2.675, 2), FORMAT(1.005e0, 2), FORMAT(9007199254740993, 0)",
        ),
        [["1.01", "0.13", "2.68", "1.00", "9,007,199,254,740,993"]
            .map(|value| Some(value.into()))
            .to_vec()],
    );
}

#[test]
fn format_applies_mysql_locale_after_rounding() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    assert_eq!(
        query_rows(
            &mut s,
            "SELECT FORMAT(1.005,2,'DE_de'), FORMAT(1234567.995,2,'de_DE'),              FORMAT(1234567.995,2,'en_IN'), FORMAT(1234567.995,2,'fr_FR'),              FORMAT(2.5e0,0,'de_DE'), FORMAT(-0.001e0,2,'de_DE'),              FORMAT(1.1e0,20,'de_DE'), FORMAT(1.005,2,'unknown_locale')",
        ),
        [[
            "1,01",
            "1.234.568,00",
            "12,34,568.00",
            "1234568,00",
            "2",
            "-0,00",
            "1,10000000000000000000",
            "1.01",
        ]
        .map(|value| Some(value.into()))],
    );
    assert_eq!(
        query_rows(&mut s, "SHOW WARNINGS"),
        [["Warning", "1649", "Unknown locale: 'unknown_locale'"].map(|value| Some(value.into()))],
    );
}
