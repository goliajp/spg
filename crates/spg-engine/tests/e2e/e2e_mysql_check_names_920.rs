//! 9.2.0 — a MySQL CHECK constraint given no name is named when it is made,
//! as MySQL 9.7 names it: `<table>_chk_<n>`, numbered in declaration order
//! (column and table checks alike) and past the highest number the table
//! has. `DROP CHECK z_chk_2` drops it, and a violation names it. SPG kept
//! PostgreSQL's names (`z_a_check`, `z_check`), which MySQL has never
//! heard of.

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
fn an_unnamed_check_takes_mysqls_name() {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    e.execute(
        "create table z (a int check (a > 0), b varchar(5), constraint cb check (b <> 'x'), \
         check (a < 100 and b is not null), check (a between 1 and 9 or a in (20, 30)), \
         c int check (c >= 0), check (c + a * 2 >= length(b)))",
    )
    .unwrap();
    let names = "select constraint_name from information_schema.table_constraints \
                 where table_name = 'z' order by 1";
    // named by CREATE TABLE itself, before any ALTER
    assert_eq!(
        text(&mut e, names),
        "cb, z_chk_1, z_chk_2, z_chk_3, z_chk_4, z_chk_5"
    );
    for sql in [
        "alter table z add check (a <> 5)",
        "alter table z add constraint zz check (c > 0)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    assert_eq!(
        text(&mut e, names),
        "cb, z_chk_1, z_chk_2, z_chk_3, z_chk_4, z_chk_5, z_chk_6, zz"
    );
    e.execute("alter table z drop check z_chk_2").unwrap();
    e.execute("alter table z add check (a <> 7)").unwrap();
    assert_eq!(
        text(&mut e, names),
        "cb, z_chk_1, z_chk_3, z_chk_4, z_chk_5, z_chk_6, z_chk_7, zz"
    );
    let err = e
        .execute("insert into z values (0, 'y', 1)")
        .unwrap_err()
        .to_string();
    assert!(err.contains("\"z_chk_1\""), "{err}");
}
