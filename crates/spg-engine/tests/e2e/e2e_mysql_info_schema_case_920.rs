//! 9.2.0 — the columns of MySQL's `information_schema` that MySQL 9.7
//! compares without regard to case (`utf8mb3_tolower_ci` names,
//! `utf8mb3_general_ci` words) do so in SPG too, in WHERE and in ORDER BY,
//! table and schema names among them under the `lower_case_table_names = 1`
//! SPG reports. SPG compared every column by its bytes, so
//! `WHERE column_name = 'ID'` missed `id`.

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
fn information_schema_compares_as_mysql() {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "create database ic",
        "use ic",
        "create table p (id int primary key, u int, Vx varchar(10), unique key uu (u))",
        "create table c (id int, pid int, constraint fk1 foreign key (pid) references p (id))",
    ] {
        e.execute(sql).unwrap();
    }
    for (sql, want) in [
        (
            "select constraint_name from information_schema.table_constraints \
             where table_schema = 'ic' order by constraint_name",
            "fk1, PRIMARY, uu",
        ),
        (
            "select table_name, column_name from information_schema.columns \
             where table_schema = 'ic' and column_name = 'ID' order by 1",
            "c id, p id",
        ),
        (
            "select column_name from information_schema.columns \
             where table_schema = 'ic' and table_name = 'p' order by column_name",
            "id, u, Vx",
        ),
        (
            "select count(*) from information_schema.columns \
             where table_schema = 'ic' and table_name = 'P'",
            "3",
        ),
        (
            "select column_name from information_schema.columns \
             where table_schema = 'ic' and is_nullable = 'no' order by 1",
            "id",
        ),
    ] {
        assert_eq!(text(&mut e, sql), want, "{sql}");
    }
}
