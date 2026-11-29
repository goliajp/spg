//! 9.2.0 — MySQL's information_schema lists the datadir's own database
//! under the name a session uses for it while that database has none yet
//! (a datadir whose tables were all made from PostgreSQL's maintenance
//! database, or one older than the stored name).

use spg_engine::{Engine, QueryResult};

fn text(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap() {
        QueryResult::Rows { rows, .. } => (rows.iter())
            .map(|r| {
                (r.values.iter())
                    .map(spg_engine::eval::value_to_text)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect::<Vec<_>>()
            .join(", "),
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_unnamed_home_database_is_listed_under_the_session_s_name() {
    let mut e = Engine::new();
    e.execute("create table h (k int primary key)").unwrap();
    assert_eq!(e.home_database(), None);
    e.set_mysql_wire_session();
    e.set_session_database("app");
    let q = "select table_schema, table_name from information_schema.tables \
             where table_name = 'h'";
    assert_eq!(text(&mut e, q), "app h");
}
