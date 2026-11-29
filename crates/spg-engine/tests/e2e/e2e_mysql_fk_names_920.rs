//! 9.2.0 — a MySQL foreign key given no name is named `<table>_ibfk_<n>`
//! when it is made, SHOW CREATE TABLE writes its ON DELETE / ON UPDATE
//! actions, and a violation answers in MySQL 9.7's words. SPG kept
//! PostgreSQL's names (`c1_pid_fkey`), so `DROP FOREIGN KEY c1_ibfk_1`
//! found nothing, wrote no action at all (a dump read back lost every
//! CASCADE), and answered violations in PostgreSQL's words.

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

fn engine() -> Engine {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "create table pa (Id int primary key, k int, unique key uk (Id, k))",
        "create table c1 (Pid int, foreign key (Pid) references pa (Id))",
        "create table c2 (a int, b int, constraint F2 foreign key (a, b) references pa (Id, k) \
         on delete restrict)",
        "create table c3 (a int)",
        "alter table c3 add foreign key (a) references pa (Id)",
        "alter table c3 add foreign key (a) references pa (Id) on delete cascade on update set null",
        "insert into pa values (1, 1)",
        "insert into c1 values (1)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    e
}

#[test]
fn an_unnamed_foreign_key_takes_mysqls_name() {
    let mut e = engine();
    let names = "select constraint_name, table_name from information_schema.table_constraints \
                 where constraint_type = 'FOREIGN KEY' order by 1";
    assert_eq!(
        text(&mut e, names),
        "c1_ibfk_1 c1, c3_ibfk_1 c3, c3_ibfk_2 c3, F2 c2"
    );
    e.execute("alter table c3 drop foreign key c3_ibfk_2")
        .unwrap();
    assert_eq!(text(&mut e, names), "c1_ibfk_1 c1, c3_ibfk_1 c3, F2 c2");
}

#[test]
fn show_create_table_writes_the_actions() {
    let mut e = engine();
    let ddl = text(&mut e, "show create table c2");
    assert!(
        ddl.contains(
            "CONSTRAINT `F2` FOREIGN KEY (`a`, `b`) REFERENCES `pa` (`Id`, `k`) ON DELETE RESTRICT\n"
        ),
        "{ddl}"
    );
    let ddl = text(&mut e, "show create table c3");
    assert!(
        ddl.contains("REFERENCES `pa` (`Id`) ON DELETE CASCADE ON UPDATE SET NULL\n"),
        "{ddl}"
    );
}

#[test]
fn a_violation_answers_in_mysqls_words() {
    let mut e = engine();
    let err = e
        .execute("insert into c1 values (2)")
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("Cannot add or update a child row: a foreign key constraint fails (`")
            && err.ends_with(
                "`.`c1`, CONSTRAINT `c1_ibfk_1` FOREIGN KEY (`Pid`) REFERENCES `pa` (`Id`))"
            ),
        "{err}"
    );
    let err = e
        .execute("delete from pa where Id = 1")
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("Cannot delete or update a parent row: a foreign key constraint fails (`")
            && err.ends_with(
                "`.`c1`, CONSTRAINT `c1_ibfk_1` FOREIGN KEY (`Pid`) REFERENCES `pa` (`Id`))"
            ),
        "{err}"
    );
}
