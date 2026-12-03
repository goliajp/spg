//! 9.2.0 — MySQL's `ALTER VIEW v [(cols)] AS select` redefines a view, as
//! MySQL 9.7.4 does, with or without ALGORITHM / DEFINER / SQL SECURITY in
//! front and WITH CHECK OPTION behind. 9.2 development turned it into a
//! syntax error (1064); 9.1.0 answered OK and changed nothing.

use crate::e2e_mysqlwire_query::{auth_open_mode, err_of, exec_ok, query_rows, spawn};

fn cells(rows: Vec<Vec<Option<String>>>) -> Vec<Vec<String>> {
    let cell = |c: Option<String>| c.unwrap_or_else(|| "NULL".into());
    rows.into_iter()
        .map(|r| r.into_iter().map(cell).collect())
        .collect()
}

#[test]
fn alter_view_as_redefines_the_view() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "create database avdb");
    exec_ok(&mut s, "use avdb");
    exec_ok(&mut s, "create table t (a int, b int)");
    exec_ok(&mut s, "insert into t values (1, 10), (2, 20)");
    exec_ok(&mut s, "create view v as select a from t");
    let names = crate::e2e_mysqlwire_query::column_names;

    exec_ok(&mut s, "alter view v as select a, b from t");
    assert_eq!(names(&mut s, "select * from v"), ["a", "b"]);
    assert_eq!(
        cells(query_rows(&mut s, "select * from v order by a")),
        [["1", "10"], ["2", "20"]]
    );

    // a column list renames, which MySQL allows where PostgreSQL would not
    exec_ok(&mut s, "alter view v (x, y) as select a, b from t");
    assert_eq!(names(&mut s, "select * from v"), ["x", "y"]);

    exec_ok(
        &mut s,
        "alter algorithm=merge definer=current_user sql security invoker \
         view v as select a from t where a > 1 with check option",
    );
    assert_eq!(cells(query_rows(&mut s, "select * from v")), [["2"]]);
    // the check option came along: the row would fall outside the view
    err_of(&mut s, "insert into v values (0)");

    exec_ok(
        &mut s,
        "alter algorithm=temptable view v as select b from t",
    );
    assert_eq!(names(&mut s, "select * from v"), ["b"]);
    exec_ok(
        &mut s,
        "alter definer=`root`@`%` view avdb.v as select a from t",
    );
    assert_eq!(names(&mut s, "select * from v"), ["a"]);

    let (errno, _, msg) = err_of(&mut s, "alter view nosuch as select 1");
    assert_eq!(
        (errno, msg.as_str()),
        (1146, "Table 'avdb.nosuch' doesn't exist")
    );
    let (errno, _, msg) = err_of(&mut s, "alter view t as select 1");
    assert_eq!((errno, msg.as_str()), (1347, "'avdb.t' is not VIEW"));
    assert_eq!(names(&mut s, "select * from t"), ["a", "b"]);

    // a column list names every column or none
    for sql in [
        "alter view v (x) as select a, b from t",
        "alter view v (x, y, z) as select a, b from t",
        "create view v2 (x) as select a, b from t",
        "create or replace view v (x) as select a, b from t",
    ] {
        let (errno, _, msg) = err_of(&mut s, sql);
        assert_eq!(errno, 1353, "{sql}: {msg}");
    }
    assert_eq!(names(&mut s, "select * from v"), ["a"]);
}
