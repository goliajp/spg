//! 9.2.0 — MySQL's math functions at the edges of their domains, as MySQL
//! 9.7 answers them. `log(x)` is the natural logarithm, `log(b, x)` the
//! logarithm to base b as a DOUBLE. A logarithm of what has none is NULL
//! with warning 3020, the error 3020 in a strict write; `sqrt` of a negative
//! and `acos` or `asin` past 1 are NULL; a result past what a DOUBLE holds
//! is error 1690. SPG took `log(8)` to base 10 (0.903 for MySQL's 2.079),
//! answered `log(2, 8)` as a NUMERIC, raised PostgreSQL's errors where MySQL
//! answers NULL, refused `log2` of an integer, and answered `acos(2)` NaN
//! and `cot(0)` Infinity.

use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, err_of, exec_ok, query_rows, spawn};

fn row(s: &mut std::net::TcpStream, sql: &str) -> String {
    let cells: Vec<String> = query_rows(s, sql)[0]
        .iter()
        .map(|v| v.clone().unwrap_or_else(|| "NULL".into()))
        .collect();
    cells.join(" ")
}

fn warnings(s: &mut std::net::TcpStream) -> Vec<String> {
    (query_rows(s, "show warnings").into_iter())
        .map(|r| {
            format!(
                "{} {}",
                r[1].clone().unwrap_or_default(),
                r[2].clone().unwrap_or_default()
            )
        })
        .collect()
}

#[test]
fn math_answers_as_mysql_does_where_its_domain_ends() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "md");
    assert_eq!(
        row(
            &mut s,
            "select log(8), log(2, 8), log(8, 2), ln(8), log2(8), log10(100), cot(1), exp(1)"
        ),
        "2.0794415416798357 3 0.33333333333333337 2.0794415416798357 3 2 0.6420926159343306 \
         2.718281828459045"
    );
    assert_eq!(
        row(&mut s, "select sqrt(-1), acos(2), asin(-2)"),
        "NULL NULL NULL"
    );
    assert_eq!(warnings(&mut s), Vec::<String>::new());
    assert_eq!(
        row(
            &mut s,
            "select log(-1), ln(0), log2(-1), log10(0), log(2, 0), log(1, 8)"
        ),
        "NULL NULL NULL NULL NULL NULL"
    );
    assert_eq!(warnings(&mut s), ["3020 Invalid argument for logarithm"; 6]);
    for (sql, msg) in [
        (
            "select exp(1000)",
            "DOUBLE value is out of range in 'exp(1000)'",
        ),
        (
            "select pow(0, -1)",
            "DOUBLE value is out of range in 'pow(0,-(1))'",
        ),
        (
            "select power(-8, 0.5)",
            "DOUBLE value is out of range in 'pow(-(8),0.5)'",
        ),
        ("select cot(0)", "DOUBLE value is out of range in 'cot(0)'"),
    ] {
        assert_eq!(
            err_of(&mut s, sql),
            (1690, "22003".to_string(), msg.to_string()),
            "{sql}"
        );
    }
    exec_ok(&mut s, "create table r (d double)");
    assert_eq!(
        err_of(&mut s, "insert into r values (log(-1))"),
        (
            3020,
            "2201E".to_string(),
            "Invalid argument for logarithm".to_string()
        )
    );
    exec_ok(&mut s, "insert ignore into r values (ln(0))");
    assert_eq!(warnings(&mut s), ["3020 Invalid argument for logarithm"]);
    assert_eq!(row(&mut s, "select count(*), count(d) from r"), "1 0");
}
