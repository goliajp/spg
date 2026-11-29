//! 9.2.0 — MySQL's `information_schema.referential_constraints` answers
//! as MySQL 9.7 does: MySQL's columns, the database as the schema, and the
//! parent's key named as SHOW INDEX names it (`PRIMARY`, or the unique
//! key's own name). SPG named a primary key `<table>_pkey` there.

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
fn referential_constraints_answer_as_mysql() {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "create database rc",
        "use rc",
        "create table pa (Id int primary key, k int, unique key Uk (k))",
        "create table r1 (p int, foreign key (p) references pa (Id) on delete cascade)",
        "create table r2 (q int, constraint Fq foreign key (q) references pa (k) on update set null)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    assert_eq!(
        text(
            &mut e,
            "select * from information_schema.referential_constraints \
             where constraint_schema = 'rc' order by constraint_name"
        ),
        "def rc Fq def rc Uk NONE SET NULL NO ACTION r2 pa, \
         def rc r1_ibfk_1 def rc PRIMARY NONE NO ACTION CASCADE r1 pa"
    );
}
