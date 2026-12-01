//! 9.2.0 — `GROUP BY floor(i)` over an integer column groups, as PostgreSQL
//! 18.6 and MySQL 9.7 do. The select list's call was rewritten to the overload
//! it reaches and the GROUP BY's was not, so the two no longer matched and SPG
//! answered "column must appear in the GROUP BY clause" in both dialects.

use spg_engine::{Engine, QueryResult};

fn rows(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}")) {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| {
                let cells: Vec<_> = r
                    .values
                    .iter()
                    .map(spg_engine::eval::value_to_text)
                    .collect();
                cells.join("|")
            })
            .collect::<Vec<_>>()
            .join(" "),
        other => panic!("{sql}: {other:?}"),
    }
}

fn grouped(mysql: bool) -> Engine {
    let mut e = Engine::new();
    e.set_mysql_dialect(mysql);
    for sql in [
        "CREATE TABLE g (i int)",
        "INSERT INTO g VALUES (1), (2), (2), (-3)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    e
}

#[test]
fn a_call_on_an_integer_groups_in_postgres() {
    let mut e = grouped(false);
    let sql = "SELECT floor(i), count(*) FROM g GROUP BY floor(i) ORDER BY 1";
    assert_eq!(rows(&mut e, sql), "-3|1 1|1 2|2");
    let sql = "SELECT round(i, 1) r, count(*) FROM g GROUP BY round(i, 1) \
               HAVING round(i, 1) > 0 ORDER BY r";
    assert_eq!(rows(&mut e, sql), "1.0|1 2.0|2");
}

#[test]
fn a_call_on_an_integer_groups_in_mysql() {
    let mut e = grouped(true);
    let sql = "SELECT floor(i), count(*) FROM g GROUP BY floor(i) ORDER BY 1";
    assert_eq!(rows(&mut e, sql), "-3|1 1|1 2|2");
    let sql = "SELECT round(i, 1) r, count(*) FROM g GROUP BY round(i, 1) ORDER BY r";
    assert_eq!(rows(&mut e, sql), "-3|1 1|1 2|2");
    let sql = "SELECT round(i), count(*) FROM g GROUP BY round(i) ORDER BY 1";
    assert_eq!(rows(&mut e, sql), "-3|1 1|1 2|2");
    let sql = "SELECT pow(i, 2), count(*) FROM g GROUP BY pow(i, 2) ORDER BY 1";
    assert_eq!(rows(&mut e, sql), "1|1 4|2 9|1");
}
