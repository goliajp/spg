//! 9.2.0 — a MySQL index or constraint keeps the case its name was written
//! in and is named without regard to case, as MySQL 9.7 does (with the
//! `lower_case_table_names = 1` SPG reports): `KEY Ka`, `CONSTRAINT Fk`
//! and `CONSTRAINT Ck CHECK` read back as written, `DROP INDEX KA` drops
//! `Ka`, a second key named `ka` is refused with 1061, and `DROP FOREIGN
//! KEY` / `DROP CHECK` drop a constraint. SPG folded every unquoted name
//! to lower case and refused the two DROP spellings as syntax errors.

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

fn run(e: &mut Engine, sqls: &[&str]) {
    for sql in sqls {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
}

fn engine() -> Engine {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    run(
        &mut e,
        &[
            "create table P (Id int primary key, U int, V int, W int, key Ka (U), unique key Ub (V), \
             constraint Cc unique (W), constraint Ck check (U > 0))",
            "create index Ix on P (W)",
            "alter table P add key Kd (V)",
            "create table C (Pid int, X int, constraint Fk foreign key (Pid) references P (Id))",
        ],
    );
    e
}

#[test]
fn a_key_keeps_the_case_it_was_written_in() {
    let mut e = engine();
    assert_eq!(
        text(
            &mut e,
            "select index_name from information_schema.statistics \
             where table_name = 'p' order by 1"
        ),
        "Cc, Ix, Ka, Kd, PRIMARY, Ub"
    );
    assert_eq!(
        text(
            &mut e,
            "select constraint_name from information_schema.table_constraints \
             where table_name in ('p', 'c') order by 1"
        ),
        "Cc, Ck, Fk, PRIMARY, Ub"
    );
    run(
        &mut e,
        &[
            "alter table P rename index KD to Kz",
            "alter table P drop index kA",
        ],
    );
    assert_eq!(
        text(
            &mut e,
            "select index_name from information_schema.statistics \
             where table_name = 'p' order by 1"
        ),
        "Cc, Ix, Kz, PRIMARY, Ub"
    );
}

#[test]
fn a_key_name_taken_in_another_case_is_refused() {
    let mut e = engine();
    for sql in [
        "create index ka on P (W)",
        "alter table P add key KA (W)",
        "alter table P add unique uB (W)",
        "create table Q (a int, key k (a), key K (a))",
    ] {
        let err = e.execute(sql).unwrap_err().to_string();
        assert!(err.contains("Duplicate key name"), "{sql}: {err}");
    }
}

#[test]
fn drop_foreign_key_and_drop_check_drop_the_constraint() {
    let mut e = engine();
    run(
        &mut e,
        &[
            "alter table C drop foreign key FK",
            "alter table P drop check CK",
        ],
    );
    assert_eq!(
        text(
            &mut e,
            "select constraint_name from information_schema.table_constraints \
             where table_name in ('p', 'c') order by 1"
        ),
        "Cc, PRIMARY, Ub"
    );
}

#[test]
fn every_place_a_key_is_named_keeps_the_case() {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    run(
        &mut e,
        &[
            "create table P (Id int primary key, U int, W int)",
            "create table E (a int constraint Cd check (a > 0))",
            "alter table P add constraint Ug unique (U)",
            "alter table P add constraint Ch check (U < 9)",
            "alter table P add unique Uw (W)",
        ],
    );
    assert_eq!(
        text(
            &mut e,
            "select constraint_name from information_schema.table_constraints \
             where table_name in ('p', 'e') order by 1"
        ),
        "Cd, Ch, PRIMARY, Ug, Uw"
    );
    let err = e
        .execute("alter table P drop index NOSUCH")
        .unwrap_err()
        .to_string();
    assert!(err.contains("\"NOSUCH\""), "{err}");
}
