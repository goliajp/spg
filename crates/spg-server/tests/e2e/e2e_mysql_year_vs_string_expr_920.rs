use crate::e2e_mysqlwire_query::{auth_open_mode, exec_ok, query_rows, spawn};

#[test]
fn year_comparisons_read_constant_string_expressions_as_years() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "CREATE TABLE yr (y YEAR UNIQUE, txt VARCHAR(8))");
    exec_ok(
        &mut s,
        "INSERT INTO yr VALUES (2007,'7'),(1970,'70'),(2000,'0'),(0,'0000')",
    );
    for (predicate, year) in [
        ("y = CONCAT('7')", "2007"),
        ("CONCAT('7') = y", "2007"),
        ("y = CONCAT_WS('', '7')", "2007"),
        ("y = CAST(CONCAT('7') AS CHAR)", "2007"),
        ("y = LOWER(CONCAT('7x'))", "2007"),
        ("y = CONCAT('0')", "2000"),
        ("y = CONCAT('0000')", "0000"),
        ("y = CONCAT(txt)", "0000"),
    ] {
        assert_eq!(
            query_rows(&mut s, &format!("SELECT y FROM yr WHERE {predicate}")),
            vec![vec![Some(year.into())]],
            "{predicate}"
        );
    }
}
