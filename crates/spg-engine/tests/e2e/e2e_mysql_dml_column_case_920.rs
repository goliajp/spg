//! 9.2.0 — a MySQL write names its columns without regard to case, as its
//! query does: `UPDATE … WHERE Id = 1`, `SET qty = …`, an INSERT or REPLACE
//! column list, and `VALUES(Qty)` in ON DUPLICATE KEY UPDATE all find a
//! column declared `Qty`, and a write's expressions read MySQL's operators
//! (`||` is OR). SPG refused each with 1054 Unknown column,
//! because an unquoted reference is folded to lower case and the write
//! paths looked it up by its exact name, so no mixed-case column could be
//! updated, deleted by or inserted into by name. The answers are MySQL
//! 9.7's.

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
fn a_write_names_its_columns_without_case() {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "create table P (Id int primary key, Name varchar(9), Qty int)",
        "insert into P values (1, 'a', 1), (2, 'B', 2), (3, 'c', 3), (4, 'd', 4)",
        "update P set Qty = Qty + 10 where Id = 1",
        "update P set qty = QTY * 2 where NAME = 'b'",
        "delete from P where ID = 3",
        "delete from P where Qty > 100 or Name like 'Z%'",
        "insert into P values (4, 'dd', 40) on duplicate key update Qty = values(Qty) + P.Qty, \
         Name = concat(Name, '!')",
        "update P p set p.Qty = p.Qty + 1 where p.Id = 2",
        "create table C (Pid int, V int)",
        "insert into C values (1, 5), (2, 6)",
        "update P join C on C.Pid = P.Id set P.Qty = P.Qty + C.V where C.V > 5",
        "delete C from C join P on P.Id = C.Pid where P.Name = 'A'",
        "insert into P (qty, ID, name) values (7, 9, 'z')",
        "insert into P set Id = 10, QTY = 1, NAME = 'y'",
        "replace into P (ID, Name, qty) values (9, 'zz', 8)",
        "delete from P where Id = 99 || Qty = 1",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    assert_eq!(
        text(&mut e, "select Id, Name, Qty from P order by Id"),
        "1 a 11, 2 B 11, 4 d! 44, 9 zz 8"
    );
    assert_eq!(text(&mut e, "select Pid, V from C order by Pid"), "2 6");
}
