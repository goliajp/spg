//! 9.2.0 — MySQL's `information_schema.table_constraints` and
//! `key_column_usage` answer as MySQL 9.7 does: catalog `def`, the
//! database as the schema, every primary key `PRIMARY`, and every unique
//! index a UNIQUE constraint, whether `CREATE UNIQUE INDEX` made it or a
//! prefixed key did. SPG answered `spg` and `public`, so a query scoped by
//! `table_schema` found nothing, named a primary key `<table>_pkey` in
//! one of the two, and listed no unique index.

use spg_engine::{Engine, QueryResult};

fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    let mut out: Vec<String> = match e.execute(sql).unwrap() {
        QueryResult::Rows { rows, .. } => (rows.iter())
            .map(|r| {
                (r.values.iter())
                    .map(spg_engine::eval::value_to_text)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect(),
        other => panic!("{other:?}"),
    };
    out.sort();
    out
}

#[test]
fn key_views_answer_as_mysql() {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "create database tq",
        "use tq",
        "create table p (id int primary key, u int, v varchar(10), w int, unique key uu (u), \
         unique (v(3)), key kw (w))",
        "create table c (id int, pid int, x int, y int, primary key (id, x), \
         constraint fk1 foreign key (pid) references p (id))",
        "create unique index ux on c (x, y)",
        "create unique index uy on c (y desc)",
    ] {
        e.execute(sql).unwrap();
    }
    let mut want = [
        "def tq fk1 tq c FOREIGN KEY YES",
        "def tq PRIMARY tq c PRIMARY KEY YES",
        "def tq ux tq c UNIQUE YES",
        "def tq uy tq c UNIQUE YES",
        "def tq PRIMARY tq p PRIMARY KEY YES",
        "def tq uu tq p UNIQUE YES",
        "def tq v tq p UNIQUE YES",
    ];
    want.sort_unstable();
    assert_eq!(
        rows(
            &mut e,
            "select * from information_schema.table_constraints where table_schema = 'tq'"
        ),
        want
    );
    let mut want = [
        "def tq fk1 def tq c pid 1 1 tq p id",
        "def tq PRIMARY def tq c id 1 NULL NULL NULL NULL",
        "def tq PRIMARY def tq c x 2 NULL NULL NULL NULL",
        "def tq ux def tq c x 1 NULL NULL NULL NULL",
        "def tq ux def tq c y 2 NULL NULL NULL NULL",
        "def tq uy def tq c y 1 NULL NULL NULL NULL",
        "def tq PRIMARY def tq p id 1 NULL NULL NULL NULL",
        "def tq uu def tq p u 1 NULL NULL NULL NULL",
        "def tq v def tq p v 1 NULL NULL NULL NULL",
    ];
    want.sort_unstable();
    assert_eq!(
        rows(
            &mut e,
            "select * from information_schema.key_column_usage where table_schema = 'tq'"
        ),
        want
    );
}
