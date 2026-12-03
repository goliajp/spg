//! 9.2.0 — MySQL names its system databases and the database a table is
//! made in. Once a database has been created, `USE` of a name nobody made
//! is 1049, but `information_schema`, `mysql`, `performance_schema` and
//! `sys` are always there; `CREATE TABLE db.t` takes `db`'s collation, not
//! the session's. Expected values are MySQL 9.7.4's.

use spg_engine::{Engine, QueryResult};

fn mysql() -> Engine {
    let mut e = Engine::new();
    e.set_mysql_dialect(true);
    e
}

fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows
            .iter()
            .map(|r| {
                let cells = r.values.iter().map(spg_engine::eval::value_to_text);
                cells.collect::<Vec<_>>().join(" | ")
            })
            .collect(),
        Ok(_) => vec![],
        Err(err) => vec![format!("ERR {err}")],
    }
}

#[test]
fn the_system_databases_are_always_there() {
    let mut e = mysql();
    e.execute("CREATE DATABASE app").expect("create");
    for db in ["information_schema", "mysql", "performance_schema", "sys"] {
        e.execute(&format!("USE {db}")).expect(db);
        assert_eq!(rows(&mut e, "SELECT DATABASE()"), [db]);
    }
    assert_eq!(
        rows(&mut e, "USE nosuchdb"),
        ["ERR unsupported: Unknown database 'nosuchdb'"]
    );
    assert_eq!(rows(&mut e, "SELECT DATABASE()"), ["sys"]);
}

#[test]
fn a_table_named_with_its_database_takes_that_databases_collation() {
    let mut e = mysql();
    e.execute("CREATE DATABASE home").expect("create");
    e.execute("USE home").expect("use");
    e.execute("CREATE DATABASE ddq COLLATE latin1_swedish_ci")
        .expect("create");
    e.execute("CREATE TABLE ddq.t (a varchar(5))").expect("t");
    e.execute("CREATE TABLE home.t2 (a varchar(5))")
        .expect("t2");
    assert_eq!(
        rows(
            &mut e,
            "SELECT table_schema, table_name, collation_name FROM information_schema.columns \
             WHERE table_schema IN ('ddq', 'home') ORDER BY 1, 2"
        ),
        [
            "ddq | t | latin1_swedish_ci",
            "home | t2 | utf8mb4_0900_ai_ci"
        ]
    );
}
