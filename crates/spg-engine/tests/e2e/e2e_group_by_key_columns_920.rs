//! Grouped by a primary key, a column the key determines is read as itself:
//! it keeps its own name (`x`, not `any_value(x)`), and a subquery reads it
//! by its bare name. MySQL 9 and PostgreSQL 18.6 answer so; SPG named the
//! column after the `any_value` it reads through, and in the MySQL dialect
//! refused the subquery: "Unknown column 'x' in 'where clause'".

use spg_engine::{Engine, QueryResult};

/// The column names and the rows `sql` answers.
fn answer(e: &mut Engine, sql: &str) -> (Vec<String>, Vec<String>) {
    let QueryResult::Rows { columns, rows } =
        e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x}"))
    else {
        panic!("{sql}: no rows");
    };
    let names = columns.iter().map(|c| c.name.clone()).collect();
    let rows = rows.iter().map(|r| format!("{:?}", r.values)).collect();
    (names, rows)
}

fn grouped(mysql: bool) -> Engine {
    let mut e = Engine::new();
    e.set_mysql_dialect(mysql);
    for sql in [
        "create table p (id int primary key, x int, y int)",
        "create table t (k int, v int)",
        "insert into p values (1, 10, 100), (2, 20, 200)",
        "insert into t values (10, 7), (20, 8)",
    ] {
        e.execute(sql).unwrap();
    }
    e
}

#[test]
fn a_key_determined_column_keeps_its_name_and_is_read_by_a_subquery() {
    for (mysql, sub, sum) in [
        (true, "(select t.v from t where t.k = x)", "y + x"),
        (false, "v", "?column?"),
    ] {
        let mut e = grouped(mysql);
        let sql = "select id, x, (select t.v from t where t.k = x) from p group by id order by id";
        assert_eq!(
            answer(&mut e, sql),
            (
                vec!["id".into(), "x".into(), sub.into()],
                vec![
                    "[Int(1), Int(10), Int(7)]".into(),
                    "[Int(2), Int(20), Int(8)]".into()
                ]
            ),
            "mysql {mysql}"
        );
        let sql = "select x from p group by id order by id";
        assert_eq!(answer(&mut e, sql).0, ["x"], "mysql {mysql}");
        let sql = "select id, y + x from p group by id order by id";
        assert_eq!(answer(&mut e, sql).0, ["id", sum], "mysql {mysql}");
    }
}
