//! 9.2.0 — a foreign key violation on the MySQL wire answers with MySQL
//! 9.7's errno and words: 1452 for a child row, 1451 for a parent row.
//! SPG answered 1452 both ways, in PostgreSQL's words.

use std::time::Duration;

use crate::common;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, err_of, exec_ok};

#[test]
fn a_foreign_key_violation_answers_as_mysql() {
    let (raw, addrs) = common::ServerBuilder::new().with_mysqlwire().spawn();
    let _guard = common::ChildGuard(raw);
    let mut my = auth_open_mode_with_db(&addrs.mysqlwire.expect("mysql"), "app");
    my.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    exec_ok(&mut my, "CREATE TABLE pa (Id int PRIMARY KEY)");
    exec_ok(
        &mut my,
        "CREATE TABLE c1 (Pid int, FOREIGN KEY (Pid) REFERENCES pa (Id))",
    );
    exec_ok(&mut my, "INSERT INTO pa VALUES (1)");
    exec_ok(&mut my, "INSERT INTO c1 VALUES (1)");
    let clause = "(`app`.`c1`, CONSTRAINT `c1_ibfk_1` FOREIGN KEY (`Pid`) REFERENCES `pa` (`Id`))";
    assert_eq!(
        err_of(&mut my, "INSERT INTO c1 VALUES (2)"),
        (
            1452,
            "23000".to_string(),
            format!("Cannot add or update a child row: a foreign key constraint fails {clause}")
        )
    );
    assert_eq!(
        err_of(&mut my, "DELETE FROM pa WHERE Id = 1"),
        (
            1451,
            "23000".to_string(),
            format!(
                "Cannot delete or update a parent row: a foreign key constraint fails {clause}"
            )
        )
    );
}
