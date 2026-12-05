use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok, query_rows, spawn};

#[test]
fn temporal_columns_join_against_string_columns() {
    let (_guard, addr) = spawn();
    let mut stream = auth_open_mode_with_db(&addr, "temporal_join");
    for sql in [
        "create table lhs (id int, d date, t time, dt datetime)",
        "insert into lhs values (1,'2020-01-02','01:02:03','2020-01-02 00:00:00')",
        "create table rhs (id int, s varchar(32), key (s))",
        "insert into rhs values (1,'2020-01-02'),(2,'01:02:03'),(3,'2020'),(4,'junk'),(5,null)",
    ] {
        exec_ok(&mut stream, sql);
    }
    for (sql, expected) in [
        ("select r.id from lhs l join rhs r on l.d = r.s", "1"),
        ("select r.id from lhs l join rhs r on l.t = r.s", "2"),
        ("select r.id from rhs r join lhs l on r.s = l.dt", "1"),
        ("select r.id from lhs l, rhs r where r.s = l.d", "1"),
        ("select r.id from lhs l left join rhs r on r.s = l.t", "2"),
    ] {
        assert_eq!(
            query_rows(&mut stream, sql),
            [[Some(expected.to_owned())]],
            "{sql}"
        );
    }
}
